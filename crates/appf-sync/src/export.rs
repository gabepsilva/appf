use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::future::Future;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::SystemTime;

use appf_core::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use uuid::Uuid;

use appf_core::b64::base64_decode;
use appf_core::client::path_segment;
use appf_core::collab::decode_document;
use appf_core::config::temporary_sibling;
use appf_core::ctx::is_uuid;
use appf_core::losses::Losses;
use appf_core::render::{render_with_losses, sanitize_filename, Rendered};
use appf_core::{AppFlowyClient, Error, Result};

use crate::progress::Progress;

pub const EXPORT_MAX_WORKERS: usize = 8;

pub const DEFAULT_PAGE_RETRIES: u32 = 2;
pub const DEFAULT_PAGE_BACKOFF_SECS: f64 = 0.4;

pub const EXPORT_TREE_DEPTH: &str = "10";

pub type ViewNames = HashMap<String, String>;

pub type PrefetchCache = HashMap<String, std::result::Result<Rendered, String>>;

#[derive(Debug, Clone, PartialEq)]
pub struct FileLosses {
    pub file: String,
    pub losses: Losses,
}

impl FileLosses {
    pub fn of(file: &Path, losses: Losses) -> Option<Self> {
        (!losses.is_empty()).then(|| Self {
            file: file.display().to_string(),
            losses,
        })
    }
}

pub const MANIFEST_FILE_NAME: &str = ".appflowy-export-manifest.json";
pub const MANIFEST_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestPage {
    pub last_edited_time: String,
    pub path: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportManifest {
    pub tool: String,
    pub manifest_version: u32,
    pub workspace_id: String,
    #[serde(default)]
    pub pages: BTreeMap<String, ManifestPage>,
}

impl ExportManifest {
    fn empty(workspace_id: &str) -> Self {
        Self {
            tool: "appflowy".to_string(),
            manifest_version: MANIFEST_VERSION,
            workspace_id: workspace_id.to_string(),
            pages: BTreeMap::new(),
        }
    }

    pub fn is_usable_for(&self, workspace_id: &str) -> bool {
        self.tool == "appflowy"
            && self.manifest_version == MANIFEST_VERSION
            && self.workspace_id == workspace_id
    }

    fn with_portable_paths(mut self) -> Self {
        for page in self.pages.values_mut() {
            page.path = page.path.replace('\\', "/");
        }
        self
    }
}

fn portable_path(path: &Path) -> String {
    let parts: Vec<_> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    parts.join("/")
}

fn path_on_this_system(base: &Path, portable: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    path.extend(portable.split('/'));
    path
}

fn digest_of(text: &[u8]) -> String {
    Uuid::new_v5(&Uuid::NAMESPACE_OID, text).to_string()
}

fn modified_at(path: &Path) -> Option<SystemTime> {
    path.metadata()
        .and_then(|metadata| metadata.modified())
        .ok()
}

fn load_manifest(
    directory: &Path,
    workspace_id: &str,
    warnings: &mut Vec<String>,
) -> ExportManifest {
    let text = match std::fs::read_to_string(directory.join(MANIFEST_FILE_NAME)) {
        Ok(text) => text,
        Err(_) => return ExportManifest::empty(workspace_id),
    };
    match serde_json::from_str::<ExportManifest>(&text) {
        Ok(manifest) if manifest.is_usable_for(workspace_id) => manifest.with_portable_paths(),
        Ok(_) | Err(_) => {
            warnings.push(
                "existing export manifest is invalid or from another workspace; \
                 exporting everything"
                    .to_string(),
            );
            ExportManifest::empty(workspace_id)
        }
    }
}

fn save_manifest(
    directory: &Path,
    workspace_id: &str,
    pages: BTreeMap<String, ManifestPage>,
) -> std::io::Result<()> {
    let manifest = ExportManifest {
        tool: "appflowy".to_string(),
        manifest_version: MANIFEST_VERSION,
        workspace_id: workspace_id.to_string(),
        pages,
    };
    let json = serde_json::to_string_pretty(&manifest).map_err(std::io::Error::other)?;
    write_in_place_of(&directory.join(MANIFEST_FILE_NAME), &json)
}

pub fn write_in_place_of(file: &Path, text: &str) -> std::io::Result<()> {
    let partial = temporary_sibling(file);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .and_then(|mut created| created.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&partial, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

fn directory_has_export_manifest(directory: &Path, workspace_id: &str) -> bool {
    std::fs::read_to_string(directory.join(MANIFEST_FILE_NAME))
        .ok()
        .and_then(|text| serde_json::from_str::<ExportManifest>(&text).ok())
        .map(|manifest| manifest.is_usable_for(workspace_id))
        .unwrap_or(false)
}

pub fn view_last_edited_time(view: &Value) -> Option<String> {
    fn as_timestamp(value: &Value) -> Option<String> {
        match value {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }
    if let Some(ts) = view.get("last_edited_time").and_then(as_timestamp) {
        return Some(ts);
    }
    view.get("extra")
        .and_then(Value::as_str)
        .and_then(|extra| serde_json::from_str::<Value>(extra).ok())
        .and_then(|extra| as_timestamp(extra.get("last_edited_time")?))
}

fn is_json_falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
    }
}

fn first_truthy<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .filter_map(|key| value.get(*key))
        .find(|v| !is_json_falsy(v))
}

pub fn encoded_collab_bytes(value: &Value) -> Option<Vec<u8>> {
    let mut current = value;
    if let Value::Object(map) = value {
        current = match map.get("doc_state") {
            Some(v) if !is_json_falsy(v) => v,
            _ => map.get("encoded_collab_v1")?,
        };
    }
    match current {
        Value::String(s) => base64_decode(s),
        Value::Array(items) => {
            let bytes: Option<Vec<u8>> = items
                .iter()
                .map(|item| item.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect();
            bytes.filter(|b| !b.is_empty())
        }
        _ => None,
    }
}

pub fn markdown_body_is_empty(markdown: &str, title: Option<&str>) -> bool {
    let mut text = markdown.trim();
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        let heading = format!("# {title}");
        let heading = heading.trim();
        if let Some(rest) = text.strip_prefix(heading) {
            text = rest;
        }
    }
    text.trim().is_empty()
}

async fn fetch_page_view_markdown(
    client: &AppFlowyClient,
    workspace_id: &str,
    view_id: &str,
    title: Option<&str>,
    names: &ViewNames,
) -> Result<Rendered> {
    let data = client
        .request(
            Method::GET,
            &format!(
                "/api/workspace/{}/page-view/{}",
                path_segment(workspace_id)?,
                path_segment(view_id)?
            ),
            None,
            None,
        )
        .await?;
    let encoded = data
        .get("data")
        .and_then(|d| d.get("encoded_collab"))
        .filter(|v| !is_json_falsy(v))
        .ok_or_else(|| Error::Other("Page response did not include encoded_collab.".into()))?;
    let bytes = encoded_collab_bytes(encoded).ok_or_else(|| {
        Error::Other("Page response encoded_collab is not a byte payload.".into())
    })?;
    let document = decode_document(&bytes)?;
    Ok(render_with_losses(&document, title, names))
}

pub async fn fetch_collab_markdown(
    client: &AppFlowyClient,
    workspace_id: &str,
    object_id: &str,
    title: Option<&str>,
) -> (Option<String>, Vec<String>) {
    let (page, attempts) =
        fetch_collab_rendered(client, workspace_id, object_id, title, &ViewNames::new()).await;
    (page.map(|page| page.markdown), attempts)
}

async fn fetch_collab_rendered(
    client: &AppFlowyClient,
    workspace_id: &str,
    object_id: &str,
    title: Option<&str>,
    names: &ViewNames,
) -> (Option<Rendered>, Vec<String>) {
    if !is_uuid(object_id) {
        return (
            None,
            vec![format!(
                "raw collab GET not sent: object id {object_id:?} is not a UUID"
            )],
        );
    }
    let workspace = match path_segment(workspace_id) {
        Ok(workspace) => workspace,
        Err(e) => return (None, vec![format!("raw collab GET not sent: {e}")]),
    };
    let path = format!("/api/workspace/v1/{workspace}/collab/{object_id}");
    let mut attempts = Vec::new();
    for collab_type in ["0", "Document"] {
        let params = [("collab_type", collab_type.to_string())];
        let data = match client
            .request(Method::GET, &path, Some(&params), None)
            .await
        {
            Ok(data) => data,
            Err(e) => {
                attempts.push(format!(
                    "raw collab GET {path} (collab_type={collab_type}): request failed: {e}"
                ));
                continue;
            }
        };
        let encoded = first_truthy(&data, &["encode_collab", "encoded_collab"])
            .and_then(encoded_collab_bytes)
            .filter(|b| !b.is_empty());
        let Some(bytes) = encoded else {
            attempts.push(format!(
                "raw collab GET {path} (collab_type={collab_type}): response had no usable encoded collab payload"
            ));
            continue;
        };
        match decode_document(&bytes) {
            Ok(document) => {
                return (Some(render_with_losses(&document, title, names)), attempts);
            }
            Err(e) => {
                attempts.push(format!(
                    "raw collab GET {path} (collab_type={collab_type}): failed to decode collab: {e}"
                ));
                continue;
            }
        }
    }
    (None, attempts)
}

pub async fn fetch_page_markdown(
    client: &AppFlowyClient,
    workspace_id: &str,
    view_id: &str,
    title: Option<&str>,
    retries: u32,
    backoff_secs: f64,
) -> Result<String> {
    let names = ViewNames::new();
    fetch_page_rendered(
        client,
        workspace_id,
        view_id,
        title,
        &names,
        retries,
        backoff_secs,
    )
    .await
    .map(|page| page.markdown)
}

pub async fn fetch_page_rendered(
    client: &AppFlowyClient,
    workspace_id: &str,
    view_id: &str,
    title: Option<&str>,
    names: &ViewNames,
    retries: u32,
    backoff_secs: f64,
) -> Result<Rendered> {
    if !is_uuid(view_id) {
        return Err(Error::Other(format!(
            "view id {view_id:?} is not a UUID; the page was not fetched"
        )));
    }
    let mut traces: Vec<String> = Vec::new();
    let mut empty_page: Option<Rendered> = None;
    let mut page_error: Option<Error> = None;
    for attempt in 0..=retries {
        match fetch_page_view_markdown(client, workspace_id, view_id, title, names).await {
            Ok(page) => {
                page_error = None;
                if !markdown_body_is_empty(&page.markdown, title) {
                    return Ok(page);
                }
                traces.push(format!(
                    "page-view GET /api/workspace/{workspace_id}/page-view/{view_id} (attempt {}): document body was empty",
                    attempt + 1
                ));
                empty_page = Some(page);
            }
            Err(e) => {
                empty_page = None;
                traces.push(format!(
                    "page-view GET /api/workspace/{workspace_id}/page-view/{view_id} (attempt {}): {e}",
                    attempt + 1
                ));
                page_error = Some(e);
            }
        }
        if attempt < retries {
            let delay = backoff_secs * 2f64.powi(attempt as i32);
            tokio::time::sleep(std::time::Duration::from_secs_f64(delay.max(0.0))).await;
        }
    }

    let (fallback, mut collab_traces) =
        fetch_collab_rendered(client, workspace_id, view_id, title, names).await;
    traces.append(&mut collab_traces);
    if let Some(page) = &fallback {
        if !markdown_body_is_empty(&page.markdown, title) {
            return Ok(page.clone());
        }
    }
    if let Some(page) = empty_page.or(fallback) {
        return Ok(page);
    }
    let root_cause = page_error
        .map(|e| e.to_string())
        .unwrap_or_else(|| "no page-view error recorded".to_string());
    Err(Error::Other(format!(
        "Could not fetch page {view_id}: root cause: {root_cause}; attempts: {}",
        traces.join(" | ")
    )))
}

pub fn collect_document_views(views: &[Value]) -> Vec<&Value> {
    fn is_document(view: &Value) -> bool {
        !view
            .get("is_space")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && view.get("layout").and_then(Value::as_i64).unwrap_or(0) == 0
            && view
                .get("view_id")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty())
    }
    fn flatten<'a>(views: &'a [Value], out: &mut Vec<&'a Value>) {
        for view in views {
            if is_document(view) {
                out.push(view);
            }
            if let Some(children) = view.get("children").and_then(Value::as_array) {
                flatten(children, out);
            }
        }
    }
    let mut out = Vec::new();
    flatten(views, &mut out);
    out
}

pub async fn prefetch_page_markdowns(
    client: &AppFlowyClient,
    workspace_id: &str,
    views: &[Value],
) -> PrefetchCache {
    let docs: Vec<(String, String)> = collect_document_views(views)
        .iter()
        .map(|view| {
            let view_id = view
                .get("view_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let name = view
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            (view_id, name)
        })
        .collect();
    let names = ViewNames::new();
    prefetch_docs(client, workspace_id, &docs, &names, &Progress::inactive()).await
}

async fn prefetch_docs(
    client: &AppFlowyClient,
    workspace_id: &str,
    docs: &[(String, String)],
    names: &ViewNames,
    progress: &Progress,
) -> PrefetchCache {
    let mut cache = HashMap::new();
    if docs.is_empty() {
        return cache;
    }
    let names = Arc::new(names.clone());
    let workers = EXPORT_MAX_WORKERS.min(docs.len());
    let semaphore = Arc::new(Semaphore::new(workers));
    let mut set = JoinSet::new();
    for (view_id, name) in docs.iter().cloned() {
        let permit = semaphore
            .clone()
            .acquire_owned()
            .await
            .expect("semaphore never closed");
        let client = client.clone();
        let workspace_id = workspace_id.to_string();
        let names = names.clone();
        set.spawn(async move {
            let _permit = permit;
            let result = fetch_page_rendered(
                &client,
                &workspace_id,
                &view_id,
                Some(&name),
                &names,
                DEFAULT_PAGE_RETRIES,
                DEFAULT_PAGE_BACKOFF_SECS,
            )
            .await
            .map_err(|e| e.to_string());
            (view_id, result)
        });
    }
    let total = docs.len();
    let mut done = 0usize;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((view_id, result)) => {
                cache.insert(view_id, result);
            }
            Err(e) => eprintln!("warning: a page fetch task failed: {e}"),
        }
        done += 1;
        progress.report(done, total, "exporting").await;
    }
    cache
}

struct EarlierFile {
    text_digest: Option<String>,
    manifest_saved_at: Option<SystemTime>,
}

impl EarlierFile {
    fn held_other_text_than(&self, file: &Path, text_on_disk: &[u8]) -> bool {
        match &self.text_digest {
            Some(digest) => *digest != digest_of(text_on_disk),
            None => modified_at(file) > self.manifest_saved_at,
        }
    }
}

enum FileState {
    HoldsThePage,
    ToBeWritten,
    ChangedByHand(Vec<u8>),
}

fn compare_with_disk(
    file: &Path,
    page_text: &str,
    earlier: Option<&EarlierFile>,
) -> std::io::Result<FileState> {
    let Some(earlier) = earlier.filter(|_| file.is_file()) else {
        return Ok(FileState::ToBeWritten);
    };
    if earlier.text_digest.as_ref() == Some(&digest_of(page_text.as_bytes())) {
        return Ok(FileState::HoldsThePage);
    }
    let text_on_disk = std::fs::read(file)?;
    if text_on_disk == page_text.as_bytes() {
        return Ok(FileState::HoldsThePage);
    }
    let is_changed_by_hand =
        !is_symbolic_link(file) && earlier.held_other_text_than(file, &text_on_disk);
    Ok(if is_changed_by_hand {
        FileState::ChangedByHand(text_on_disk)
    } else {
        FileState::ToBeWritten
    })
}

fn discard(file: &Path) {
    let _ = std::fs::remove_file(file);
}

fn keep_local_copy(file: &Path, text: &[u8]) -> std::io::Result<PathBuf> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let mut counter = 1u32;
    loop {
        let ending = match counter {
            1 => String::new(),
            _ => format!("-{counter}"),
        };
        let copy = file.with_file_name(format!("{name}.local-copy{ending}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&copy)
        {
            Ok(mut created) => {
                return created
                    .write_all(text)
                    .map(|()| copy.clone())
                    .inspect_err(|_| discard(&copy));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => counter += 1,
            Err(e) => return Err(e),
        }
    }
}

struct PagePlan<'a> {
    view: &'a Value,
    subdir: Option<PathBuf>,
    file: Option<PathBuf>,
    earlier: Option<EarlierFile>,
    record: Option<ManifestPage>,
    children: Vec<PagePlan<'a>>,
}

#[derive(Default)]
struct TakenPaths(HashSet<String>);

impl TakenPaths {
    fn key(path: &Path) -> String {
        path.to_string_lossy().to_lowercase()
    }

    fn contains(&self, path: &Path) -> bool {
        self.0.contains(&Self::key(path))
    }

    fn take(&mut self, path: &Path) {
        self.0.insert(Self::key(path));
    }
}

fn stem_and_ending(path: &Path) -> (String, String) {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ending = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (stem, ending)
}

fn free_variant(path: &Path, taken: &TakenPaths) -> PathBuf {
    let (stem, ending) = stem_and_ending(path);
    let mut counter = 2u32;
    loop {
        let candidate = path.with_file_name(format!("{stem} ({counter}){ending}"));
        if !taken.contains(&candidate) && !candidate.exists() {
            return candidate;
        }
        counter += 1;
    }
}

fn is_this_path_or_a_numbered_variant(natural: &Path, earlier: &Path) -> bool {
    if earlier == natural {
        return true;
    }
    let (stem, ending) = stem_and_ending(natural);
    let number = earlier
        .file_name()
        .and_then(OsStr::to_str)
        .and_then(|name| name.strip_prefix(&format!("{stem} (")))
        .and_then(|rest| rest.strip_suffix(&format!("){ending}")));
    earlier.parent() == natural.parent()
        && number.is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn fallback_file_name(view: &Value) -> String {
    let from_view_id: String = view
        .get("view_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .take(8)
        .collect();
    if from_view_id.is_empty() {
        "untitled".to_string()
    } else {
        from_view_id
    }
}

pub(crate) fn planned_path_inside_base(
    base: &Path,
    directory: &Path,
    file_name: &str,
) -> Option<PathBuf> {
    let is_one_plain_name = Path::new(file_name).file_name() == Some(OsStr::new(file_name));
    let path = directory.join(file_name);
    let is_below_base = path.strip_prefix(base).is_ok_and(|relative| {
        relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    });
    (is_one_plain_name && is_below_base).then_some(path)
}

fn is_reserved_on_windows(stem: &str) -> bool {
    let stem = stem.trim_end().to_ascii_uppercase();
    let is_numbered_port = ["COM", "LPT"]
        .iter()
        .filter_map(|port| stem.strip_prefix(port))
        .any(|number| matches!(number.as_bytes(), [b'1'..=b'9']));
    is_numbered_port || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
}

pub(crate) fn allowed_on_windows(file_name: &str) -> String {
    let stem = file_name.split('.').next().unwrap_or_default();
    if is_reserved_on_windows(stem) {
        format!("{stem}_{}", &file_name[stem.len()..])
    } else {
        file_name.to_string()
    }
}

fn children_of(view: &Value) -> &[Value] {
    view.get("children")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn is_document(view: &Value) -> bool {
    view.get("layout").and_then(Value::as_i64).unwrap_or(0) == 0
}

fn is_space(view: &Value) -> bool {
    view.get("is_space")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub fn count_pages(views: &[Value]) -> usize {
    views
        .iter()
        .map(|view| {
            usize::from(is_document(view) && !is_space(view)) + count_pages(children_of(view))
        })
        .sum()
}

struct EarlierExport<'m> {
    base: &'m Path,
    pages: &'m BTreeMap<String, ManifestPage>,
    saved_at: Option<SystemTime>,
}

impl EarlierExport<'_> {
    fn record(&self, view: &Value) -> Option<&ManifestPage> {
        self.pages.get(view.get("view_id")?.as_str()?)
    }

    fn file(&self, view: &Value) -> Option<PathBuf> {
        Some(path_on_this_system(self.base, &self.record(view)?.path))
    }

    fn folder(&self, view: &Value) -> Option<PathBuf> {
        if self.pages.is_empty() || children_of(view).is_empty() {
            return None;
        }
        match self.file(view) {
            Some(file) => Some(file.parent()?.to_path_buf()),
            None => self.folder_holding(children_of(view)),
        }
    }

    fn folder_holding(&self, siblings: &[Value]) -> Option<PathBuf> {
        siblings.iter().find_map(|view| {
            if !is_document(view) {
                return self.folder_holding(children_of(view));
            }
            let place = match children_of(view) {
                [] => self.file(view),
                _ => self.folder(view),
            };
            Some(place?.parent()?.to_path_buf())
        })
    }

    fn folders(&self, views: &[Value], found: &mut TakenPaths) {
        for view in views {
            if let Some(folder) = self.folder(view) {
                found.take(&folder);
            }
            self.folders(children_of(view), found);
        }
    }
}

fn plan_export<'a>(
    views: &'a [Value],
    base: &Path,
    manifest: &ExportManifest,
    warnings: &mut Vec<String>,
) -> Vec<PagePlan<'a>> {
    let earlier = EarlierExport {
        base,
        pages: &manifest.pages,
        saved_at: modified_at(&base.join(MANIFEST_FILE_NAME)),
    };
    let mut earlier_folders = TakenPaths::default();
    earlier.folders(views, &mut earlier_folders);
    let mut taken = TakenPaths::default();
    plan_views(
        views,
        base,
        &earlier,
        &earlier_folders,
        &mut taken,
        warnings,
    )
}

fn plan_views<'a>(
    views: &'a [Value],
    directory: &Path,
    earlier: &EarlierExport<'_>,
    earlier_folders: &TakenPaths,
    taken: &mut TakenPaths,
    warnings: &mut Vec<String>,
) -> Vec<PagePlan<'a>> {
    let base = earlier.base;
    let mut plans = Vec::new();
    for view in views {
        let name = view.get("name").and_then(Value::as_str).unwrap_or_default();
        let children = children_of(view);
        let plain_filename = sanitize_filename(name, &fallback_file_name(view));
        let filename = allowed_on_windows(&plain_filename);

        if !is_document(view) {
            let layout_display = view
                .get("layout")
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "0".to_string());
            warnings.push(format!(
                "skipped non-document view '{name}' (layout {layout_display})"
            ));
            plans.extend(plan_views(
                children,
                directory,
                earlier,
                earlier_folders,
                taken,
                warnings,
            ));
            continue;
        }

        let (Some(natural), Some(natural_leaf_file)) = (
            planned_path_inside_base(base, directory, &filename),
            planned_path_inside_base(base, directory, &format!("{filename}.md")),
        ) else {
            warnings.push(format!(
                "failed to export '{name}': its file name would leave the export directory"
            ));
            continue;
        };

        let unmarked_folder = directory.join(&plain_filename);
        let unmarked_file = directory.join(format!("{plain_filename}.md"));
        let reusable =
            |natural: &Path, unmarked: &Path, earlier: Option<PathBuf>, taken: &TakenPaths| {
                earlier
                    .filter(|path| {
                        is_this_path_or_a_numbered_variant(natural, path)
                            || is_this_path_or_a_numbered_variant(unmarked, path)
                    })
                    .filter(|path| !taken.contains(path))
            };

        let mut subdir = None;
        if !children.is_empty() {
            let dir = reusable(&natural, &unmarked_folder, earlier.folder(view), taken)
                .filter(|path| !path.is_file())
                .unwrap_or_else(|| {
                    let is_free = !taken.contains(&natural)
                        && !earlier_folders.contains(&natural)
                        && !natural.is_file();
                    if is_free {
                        natural
                    } else {
                        free_variant(&natural, taken)
                    }
                });
            taken.take(&dir);
            if let Some(link) = linked_folder_below(base, &dir) {
                warn_once(warnings, linked_folder_failure(&link));
                continue;
            }
            subdir = Some(dir);
        }

        let mut file = None;
        let mut earlier_file = None;
        let mut record = None;
        if !is_space(view) {
            let natural_file = match &subdir {
                Some(dir) => dir.join("README.md"),
                None => natural_leaf_file,
            };
            let target = reusable(&natural_file, &unmarked_file, earlier.file(view), taken)
                .filter(|path| !path.is_dir())
                .unwrap_or_else(|| {
                    if taken.contains(&natural_file) || natural_file.exists() {
                        free_variant(&natural_file, taken)
                    } else {
                        natural_file
                    }
                });
            taken.take(&target);
            earlier_file = earlier
                .record(view)
                .filter(|old| path_on_this_system(base, &old.path) == target)
                .map(|old| EarlierFile {
                    text_digest: old.text_digest.clone(),
                    manifest_saved_at: earlier.saved_at,
                });
            if view.get("view_id").is_some_and(Value::is_string) {
                record = Some(ManifestPage {
                    last_edited_time: view_last_edited_time(view).unwrap_or_default(),
                    path: portable_path(target.strip_prefix(base).unwrap_or(&target)),
                    title: name.to_string(),
                    text_digest: None,
                });
            }
            file = Some(target);
        }

        let child_plans = match &subdir {
            Some(dir) => plan_views(children, dir, earlier, earlier_folders, taken, warnings),
            None => Vec::new(),
        };
        plans.push(PagePlan {
            view,
            subdir,
            file,
            earlier: earlier_file,
            record,
            children: child_plans,
        });
    }
    plans
}

fn view_ids<'v>(views: &'v [Value], found: &mut HashSet<&'v str>) {
    for view in views {
        found.extend(view.get("view_id").and_then(Value::as_str));
        view_ids(children_of(view), found);
    }
}

fn keep_earlier_records(
    views: &[Value],
    earlier: ExportManifest,
    pages: &mut BTreeMap<String, ManifestPage>,
) {
    let mut in_this_run = HashSet::new();
    view_ids(views, &mut in_this_run);
    let mut recorded = TakenPaths::default();
    for page in pages.values() {
        recorded.take(Path::new(&page.path));
    }
    for (view_id, mut page) in earlier.pages {
        if pages.contains_key(&view_id) || recorded.contains(Path::new(&page.path)) {
            continue;
        }
        if in_this_run.contains(view_id.as_str()) {
            page.last_edited_time.clear();
        }
        pages.insert(view_id, page);
    }
}

fn collect_planned_fetches(plans: &[PagePlan<'_>]) -> Vec<(String, String)> {
    fn walk(plans: &[PagePlan<'_>], out: &mut Vec<(String, String)>) {
        for plan in plans {
            if !is_space(plan.view) {
                if let Some(view_id) = plan
                    .view
                    .get("view_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    let name = plan
                        .view
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    out.push((view_id.to_string(), name.to_string()));
                }
            }
            walk(&plan.children, out);
        }
    }
    let mut docs = Vec::new();
    walk(plans, &mut docs);
    docs
}

fn is_symbolic_link(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.file_type().is_symlink())
}

fn linked_folder_below(base: &Path, folder: &Path) -> Option<PathBuf> {
    folder
        .ancestors()
        .take_while(|ancestor| *ancestor != base)
        .filter(|ancestor| is_symbolic_link(ancestor))
        .last()
        .map(Path::to_path_buf)
}

fn linked_folder_failure(link: &Path) -> String {
    format!(
        "failed to create folder '{}': a symbolic link stands there, and export does not write \
         through it. The pages that belong below it were not exported. Remove or rename the \
         link, or export into a new folder.",
        link.display()
    )
}

fn warn_once(warnings: &mut Vec<String>, warning: String) {
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

fn planned_folder<'p>(plan: &'p PagePlan<'_>) -> Option<&'p Path> {
    plan.subdir
        .as_deref()
        .or_else(|| plan.file.as_deref().and_then(Path::parent))
}

#[derive(Debug, PartialEq)]
enum PageOutcome {
    Unchanged,
    Written,
}

fn update_page_file(
    base: &Path,
    file: &Path,
    text: &str,
    earlier: Option<&EarlierFile>,
    warnings: &mut Vec<String>,
) -> std::result::Result<PageOutcome, String> {
    if let Some(link) = file
        .parent()
        .and_then(|folder| linked_folder_below(base, folder))
    {
        return Err(linked_folder_failure(&link));
    }
    let failure = |e| format!("failed to write '{}': {e}", file.display());
    let copy = match compare_with_disk(file, text, earlier).map_err(failure)? {
        FileState::HoldsThePage => return Ok(PageOutcome::Unchanged),
        FileState::ToBeWritten => None,
        FileState::ChangedByHand(local) => Some(keep_local_copy(file, &local).map_err(failure)?),
    };
    if let Err(e) = write_in_place_of(file, text) {
        copy.iter().for_each(|copy| discard(copy));
        return Err(failure(e));
    }
    if let Some(copy) = copy {
        warnings.push(format!(
            "'{}' was changed on disk after the last export, and its text is not the text of the \
             page in AppFlowy. The page was written to that file; the changed text was kept in \
             '{}'.",
            file.display(),
            copy.display()
        ));
    }
    Ok(PageOutcome::Written)
}

#[allow(clippy::too_many_arguments)]
fn execute_page_plans<'a>(
    client: &'a AppFlowyClient,
    workspace_id: &'a str,
    base: &'a Path,
    plans: &'a [PagePlan<'a>],
    names: &'a ViewNames,
    exported: &'a mut Vec<String>,
    losses: &'a mut Vec<FileLosses>,
    warnings: &'a mut Vec<String>,
    unchanged: &'a mut usize,
    cache: &'a PrefetchCache,
    pages: &'a mut BTreeMap<String, ManifestPage>,
) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        for plan in plans {
            let view = plan.view;
            let name = view.get("name").and_then(Value::as_str).unwrap_or_default();
            if let Some(link) =
                planned_folder(plan).and_then(|folder| linked_folder_below(base, folder))
            {
                warn_once(warnings, linked_folder_failure(&link));
                continue;
            }
            if let Some(dir) = &plan.subdir {
                if !dir.exists() {
                    if let Err(e) = std::fs::create_dir(dir) {
                        warnings.push(format!("failed to create folder for '{name}': {e}"));
                        continue;
                    }
                }
            }

            if !is_space(view) {
                match view.get("view_id").and_then(Value::as_str) {
                    Some(view_id) => {
                        let page = match cache.get(view_id) {
                            Some(cached) => cached.clone(),
                            None => fetch_page_rendered(
                                client,
                                workspace_id,
                                view_id,
                                Some(name),
                                names,
                                DEFAULT_PAGE_RETRIES,
                                DEFAULT_PAGE_BACKOFF_SECS,
                            )
                            .await
                            .map_err(|e| e.to_string()),
                        };
                        match (page, &plan.file) {
                            (
                                Ok(Rendered {
                                    markdown,
                                    losses: lost,
                                }),
                                Some(file),
                            ) => {
                                let earlier = plan.earlier.as_ref();
                                match update_page_file(base, file, &markdown, earlier, warnings) {
                                    Ok(outcome) => {
                                        if outcome == PageOutcome::Written {
                                            exported.push(file.display().to_string());
                                            losses.extend(FileLosses::of(file, lost));
                                        } else {
                                            *unchanged += 1;
                                        }
                                        if let Some(record) = &plan.record {
                                            let record = ManifestPage {
                                                text_digest: Some(digest_of(markdown.as_bytes())),
                                                ..record.clone()
                                            };
                                            pages.insert(view_id.to_string(), record);
                                        }
                                    }
                                    Err(failure) => warn_once(warnings, failure),
                                }
                            }
                            (Ok(_), None) => {}
                            (Err(e), _) => {
                                warnings.push(format!("failed to export '{name}': {e}"));
                            }
                        }
                    }
                    None => warnings.push(format!("failed to export '{name}': missing view_id")),
                }
            }

            execute_page_plans(
                client,
                workspace_id,
                base,
                &plan.children,
                names,
                exported,
                losses,
                warnings,
                unchanged,
                cache,
                pages,
            )
            .await;
        }
    })
}

pub async fn export_views_to_directory(
    client: &AppFlowyClient,
    workspace_id: &str,
    views: &[Value],
    directory: &Path,
    exported: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    export_views_to_directory_stats(
        client,
        workspace_id,
        views,
        directory,
        exported,
        warnings,
        None,
        &Progress::inactive(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn export_views_to_directory_stats(
    client: &AppFlowyClient,
    workspace_id: &str,
    views: &[Value],
    directory: &Path,
    exported: &mut Vec<String>,
    warnings: &mut Vec<String>,
    skipped: Option<&mut usize>,
    progress: &Progress,
) -> Result<()> {
    export_views_to_directory_with_losses(
        client,
        workspace_id,
        views,
        directory,
        &ViewNames::new(),
        exported,
        warnings,
        &mut Vec::new(),
        skipped,
        progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn export_views_to_directory_with_losses(
    client: &AppFlowyClient,
    workspace_id: &str,
    views: &[Value],
    directory: &Path,
    names: &ViewNames,
    exported: &mut Vec<String>,
    warnings: &mut Vec<String>,
    losses: &mut Vec<FileLosses>,
    skipped: Option<&mut usize>,
    progress: &Progress,
) -> Result<()> {
    let manifest = load_manifest(directory, workspace_id, warnings);
    let plans = plan_export(views, directory, &manifest, warnings);
    let docs = collect_planned_fetches(&plans);
    let cache = prefetch_docs(client, workspace_id, &docs, names, progress).await;
    let mut skipped_count = 0usize;
    let mut pages = BTreeMap::new();
    execute_page_plans(
        client,
        workspace_id,
        directory,
        &plans,
        names,
        exported,
        losses,
        warnings,
        &mut skipped_count,
        &cache,
        &mut pages,
    )
    .await;
    keep_earlier_records(views, manifest, &mut pages);
    if let Err(e) = save_manifest(directory, workspace_id, pages) {
        warnings.push(format!(
            "the export manifest was not written, so a later export cannot tell which pages changed: {e}"
        ));
    }
    if let Some(out) = skipped {
        *out = skipped_count;
    }
    Ok(())
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    fn home_dir() -> Option<PathBuf> {
        #[cfg(windows)]
        {
            std::env::var_os("USERPROFILE").map(PathBuf::from)
        }
        #[cfg(not(windows))]
        {
            std::env::var_os("HOME").map(PathBuf::from)
        }
    }
    if raw == "~" {
        if let Some(home) = home_dir() {
            return home;
        }
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Some(home) = home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(raw)
}

pub fn prepare_destination_directory(raw: &str, workspace_id: &str) -> Result<PathBuf> {
    let directory = expand_tilde(raw);
    if directory.as_os_str().is_empty() {
        return Err(Error::Validation(
            "-o needs a new or empty directory. For the current folder, write `-o .`.".into(),
        ));
    }
    if directory.exists() {
        let mut entries = std::fs::read_dir(&directory).map_err(|e| {
            Error::Other(format!(
                "Failed to read destination directory {}: {e}",
                directory.display()
            ))
        })?;
        if entries.next().is_some() && !directory_has_export_manifest(&directory, workspace_id) {
            return Err(Error::Validation(format!(
                "Destination directory is not empty: {}. Pick a new or empty directory.",
                directory.display()
            )));
        }
    }
    std::fs::create_dir_all(&directory).map_err(|e| {
        Error::Other(format!(
            "Failed to create directory {}: {e}",
            directory.display()
        ))
    })?;
    Ok(directory)
}

pub fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    free_variant(path, &TakenPaths::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encoded_collab_bytes_normalizes_variants() {
        assert_eq!(
            encoded_collab_bytes(&json!([72, 105])),
            Some(b"Hi".to_vec())
        );
        assert_eq!(
            encoded_collab_bytes(&json!({"state_vector": [0], "doc_state": [72, 105]})),
            Some(b"Hi".to_vec())
        );
        assert_eq!(
            encoded_collab_bytes(&json!({"doc_state": "SGk="})),
            Some(b"Hi".to_vec())
        );
        assert_eq!(encoded_collab_bytes(&json!("aGk=")), Some(b"hi".to_vec()));
        assert_eq!(
            encoded_collab_bytes(&json!({"doc_state": [], "encoded_collab_v1": [72, 105]})),
            Some(b"Hi".to_vec())
        );
        assert_eq!(encoded_collab_bytes(&json!([])), None);
        assert_eq!(encoded_collab_bytes(&json!(42)), None);
        assert_eq!(encoded_collab_bytes(&json!({})), None);
        assert_eq!(encoded_collab_bytes(&json!([256])), None);
    }

    #[test]
    fn markdown_body_emptiness_matches_python() {
        assert!(markdown_body_is_empty("# Title", Some("Title")));
        assert!(markdown_body_is_empty("  # Title\n\n  ", Some("Title")));
        assert!(!markdown_body_is_empty("# Title\n\nbody", Some("Title")));
        assert!(!markdown_body_is_empty("# Title", Some("Other")));
        assert!(markdown_body_is_empty("", None));
        assert!(!markdown_body_is_empty("# Title", Some("")));
    }

    #[test]
    fn fallback_file_name_keeps_only_letters_digits_and_dashes_of_the_view_id() {
        for (view_id, expected) in [
            ("0a1b2c3d-0000-4000-8000-000000000001", "0a1b2c3d"),
            ("../../..", "untitled"),
            ("/", "untitled"),
            ("", "untitled"),
            (".hidden", "hidden"),
            ("../../etc/passwd", "etcpassw"),
            ("a\\..\\b", "ab"),
        ] {
            assert_eq!(
                fallback_file_name(&json!({"view_id": view_id})),
                expected,
                "{view_id}"
            );
        }
        assert_eq!(fallback_file_name(&json!({})), "untitled");
    }

    #[test]
    fn planned_path_is_refused_when_the_name_is_not_one_plain_file_name() {
        let base = Path::new("out");
        let nested = base.join("Space");
        for name in [
            "",
            ".",
            "..",
            "/",
            "/etc",
            "../x",
            "a/../../x",
            "a/b",
            "a/.",
            "a/",
            "./a",
        ] {
            assert_eq!(planned_path_inside_base(base, base, name), None, "{name}");
            assert_eq!(
                planned_path_inside_base(base, &nested, name),
                None,
                "{name}"
            );
        }
    }

    #[test]
    fn planned_path_is_refused_when_the_directory_is_not_below_the_base() {
        let base = Path::new("out");
        for directory in ["elsewhere", "out/..", "out/Space/../..", "/", ""] {
            assert_eq!(
                planned_path_inside_base(base, Path::new(directory), "Page.md"),
                None,
                "{directory}"
            );
        }
    }

    #[test]
    fn planned_path_is_kept_for_a_plain_name_below_the_base() {
        let base = Path::new("out");
        let nested = base.join("Space");
        assert_eq!(
            planned_path_inside_base(base, base, "Space"),
            Some(nested.clone())
        );
        assert_eq!(
            planned_path_inside_base(base, &nested, "Page (2).md"),
            Some(nested.join("Page (2).md"))
        );
        assert_eq!(
            planned_path_inside_base(base, &nested, "..-..-x"),
            Some(nested.join("..-..-x"))
        );
    }

    #[test]
    fn plan_drops_a_view_whose_file_name_would_leave_the_base() {
        let views = json!([
            {"view_id": "00000000-0000-4000-8000-000000000001", "name": "Kept", "layout": 0},
        ]);
        let base = Path::new("out");
        let earlier = EarlierExport {
            base,
            pages: &BTreeMap::new(),
            saved_at: None,
        };
        let mut taken = TakenPaths::default();
        let mut warnings = Vec::new();
        let plans = plan_views(
            views.as_array().unwrap(),
            Path::new("out/.."),
            &earlier,
            &TakenPaths::default(),
            &mut taken,
            &mut warnings,
        );
        assert!(plans.is_empty());
        assert!(taken.0.is_empty());
        assert_eq!(
            warnings,
            vec!["failed to export 'Kept': its file name would leave the export directory"]
        );
    }

    #[test]
    fn only_a_numbered_copy_in_the_same_folder_counts_as_a_variant() {
        let natural = Path::new("out/General/Page.md");
        for (earlier, expected) in [
            ("out/General/Page.md", true),
            ("out/General/Page (2).md", true),
            ("out/General/Page (12).md", true),
            ("out/General/Page (x).md", false),
            ("out/General/Page ().md", false),
            ("out/General/Page 2.md", false),
            ("out/General/Page (2).txt", false),
            ("out/General/Other (2).md", false),
            ("out/Other/Page (2).md", false),
            ("out/General/../Page (2).md", false),
            ("out/General/../../Page.md", false),
        ] {
            assert_eq!(
                is_this_path_or_a_numbered_variant(natural, Path::new(earlier)),
                expected,
                "{earlier}"
            );
        }
    }

    #[test]
    fn collect_document_views_flattens_to_documents() {
        let views = json!([
            {"view_id": "s", "name": "Space", "is_space": true, "layout": 0,
             "children": [
                {"view_id": "p1", "name": "Doc", "layout": 0},
                {"view_id": "g", "name": "Grid", "layout": 2},
                {"view_id": "", "name": "NoId", "layout": 0},
             ]},
        ]);
        let docs = collect_document_views(views.as_array().unwrap());
        let ids: Vec<&str> = docs
            .iter()
            .filter_map(|v| v.get("view_id").and_then(Value::as_str))
            .collect();
        assert_eq!(ids, ["p1"]);
    }

    #[test]
    fn destination_directory_rejects_non_empty_before_creating() {
        let base = std::env::temp_dir().join(format!(
            "appflowy-export-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("existing.txt"), "x").unwrap();
        let err = prepare_destination_directory(base.to_str().unwrap(), "ws").unwrap_err();
        assert!(
            matches!(err, Error::Validation(ref m) if m.contains("Destination directory is not empty"))
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn destination_directory_with_manifest_allows_incremental_reexport() {
        let base = std::env::temp_dir().join(format!(
            "appflowy-export-test-manifest-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("Page.md"), "# P").unwrap();
        let manifest = ExportManifest {
            tool: "appflowy".to_string(),
            manifest_version: MANIFEST_VERSION,
            workspace_id: "ws".to_string(),
            pages: BTreeMap::new(),
        };
        std::fs::write(
            base.join(MANIFEST_FILE_NAME),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        prepare_destination_directory(base.to_str().unwrap(), "ws")
            .expect("manifest directory is reusable");
        let other = ExportManifest {
            workspace_id: "other".to_string(),
            ..ExportManifest::empty("other")
        };
        std::fs::write(
            base.join(MANIFEST_FILE_NAME),
            serde_json::to_string_pretty(&other).unwrap(),
        )
        .unwrap();
        let err = prepare_destination_directory(base.to_str().unwrap(), "ws").unwrap_err();
        assert!(matches!(err, Error::Validation(_)));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn export_walks_spaces_and_skips_non_documents_offline() {
        let views = json!([
            {"view_id": "s", "name": "My Space", "is_space": true, "layout": 0,
             "children": [
                {"view_id": "g", "name": "Board", "is_space": false, "layout": 3},
             ]},
        ]);
        let base = std::env::temp_dir().join(format!(
            "appflowy-export-walk-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let client = AppFlowyClient::new(None, None, "http://127.0.0.1:1".to_string());
        let mut exported = Vec::new();
        let mut warnings = Vec::new();
        export_views_to_directory(
            &client,
            "ws",
            views.as_array().unwrap(),
            &base,
            &mut exported,
            &mut warnings,
        )
        .await
        .unwrap();
        assert!(base.join("My Space").is_dir());
        assert!(exported.is_empty());
        assert_eq!(
            warnings,
            vec!["skipped non-document view 'Board' (layout 3)".to_string()]
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn fetch_page_markdown_failure_reports_all_attempts() {
        let server = httpmock::MockServer::start_async().await;
        for path in [
            "/api/workspace/ws/page-view/00000000-0000-4000-8000-00000000000f",
            "/api/workspace/v1/ws/collab/00000000-0000-4000-8000-00000000000f",
        ] {
            server
                .mock_async(|when, then| {
                    when.method(httpmock::Method::GET).path(path);
                    then.status(404)
                        .json_body(json!({"code": 1000, "message": "Collab not found"}));
                })
                .await;
        }
        let client = AppFlowyClient::new(Some("e".into()), Some("p".into()), server.base_url());
        client.set_access_token(Some("t".into())).await;
        client.set_refresh_token(Some("r".into())).await;
        let err = fetch_page_markdown(
            &client,
            "ws",
            "00000000-0000-4000-8000-00000000000f",
            Some("T"),
            1,
            0.0,
        )
        .await
        .unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains("Could not fetch page 00000000-0000-4000-8000-00000000000f"),
            "{message}"
        );
        assert!(message.contains("root cause:"), "{message}");
        assert!(message.contains("page-view GET"), "{message}");
        assert!(message.contains("attempt 1"), "{message}");
        assert!(message.contains("attempt 2"), "{message}");
        assert!(message.contains("collab_type=0"), "{message}");
        assert!(message.contains("collab_type=Document"), "{message}");
    }

    use yrs::{ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

    fn collab_update(texts: &[&str]) -> Vec<u8> {
        let doc = Doc::new();
        let data = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let document = data.insert(&mut txn, "document", MapPrelim::default());
        document.insert(&mut txn, "page_id", "root");
        let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
        let root = blocks.insert(&mut txn, "root", MapPrelim::default());
        root.insert(&mut txn, "ty", "page");
        root.insert(&mut txn, "data", "{}");
        root.insert(&mut txn, "children", "c_root");
        let ids: Vec<String> = (0..texts.len()).map(|i| format!("b{i}")).collect();
        for id in &ids {
            let block = blocks.insert(&mut txn, id.clone(), MapPrelim::default());
            block.insert(&mut txn, "ty", "paragraph");
            block.insert(&mut txn, "data", "{}");
            block.insert(&mut txn, "children", format!("c_{id}"));
            block.insert(&mut txn, "external_id", format!("t_{id}"));
        }
        let meta = document.insert(&mut txn, "meta", MapPrelim::default());
        let children_map = meta.insert(&mut txn, "children_map", MapPrelim::default());
        let root_children: ArrayPrelim = ids.iter().cloned().collect();
        children_map.insert(&mut txn, "c_root", root_children);
        for id in &ids {
            children_map.insert(&mut txn, format!("c_{id}"), ArrayPrelim::default());
        }
        let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
        for (id, text) in ids.iter().zip(texts) {
            text_map.insert(&mut txn, format!("t_{id}"), TextPrelim::new(*text));
        }
        drop(txn);
        let update = doc
            .transact()
            .encode_state_as_update_v1(&StateVector::default());
        update
    }

    fn page_view_body(update: &[u8]) -> Value {
        json!({"data": {"data": {"encoded_collab":
            update.iter().map(|b| *b as u64).collect::<Vec<u64>>()}}})
    }

    async fn httpmock_client(server: &httpmock::MockServer) -> AppFlowyClient {
        let client = AppFlowyClient::new(Some("e".into()), Some("p".into()), server.base_url());
        client.set_access_token(Some("t".into())).await;
        client.set_refresh_token(Some("r".into())).await;
        client
    }

    fn temp_export_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "appflowy-export-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    async fn mock_page_views<'a>(
        server: &'a httpmock::MockServer,
        pages: &[(&str, &str)],
    ) -> HashMap<String, httpmock::Mock<'a>> {
        let mut mocks = HashMap::new();
        for (view_id, text) in pages {
            let update = collab_update(&[text]);
            let path = format!("/api/workspace/ws/page-view/{view_id}");
            let mock = server
                .mock_async(move |when, then| {
                    when.method(httpmock::Method::GET).path(path);
                    then.status(200).json_body(page_view_body(&update));
                })
                .await;
            mocks.insert(view_id.to_string(), mock);
        }
        mocks
    }

    #[test]
    fn manifest_load_degrades_to_full_export_on_bad_input() {
        let dir = temp_export_dir("manifest-load");
        std::fs::create_dir_all(&dir).unwrap();
        let mut warnings = Vec::new();
        assert_eq!(
            load_manifest(&dir, "ws", &mut warnings),
            ExportManifest::empty("ws")
        );
        assert!(warnings.is_empty());
        std::fs::write(dir.join(MANIFEST_FILE_NAME), "{not json").unwrap();
        let mut warnings = Vec::new();
        assert_eq!(
            load_manifest(&dir, "ws", &mut warnings),
            ExportManifest::empty("ws")
        );
        assert_eq!(warnings.len(), 1);
        std::fs::write(
            dir.join(MANIFEST_FILE_NAME),
            serde_json::to_string(&ExportManifest {
                tool: "appflowy".to_string(),
                manifest_version: MANIFEST_VERSION,
                workspace_id: "other-ws".to_string(),
                pages: BTreeMap::new(),
            })
            .unwrap(),
        )
        .unwrap();
        let mut warnings = Vec::new();
        assert_eq!(
            load_manifest(&dir, "ws", &mut warnings),
            ExportManifest::empty("ws")
        );
        assert_eq!(warnings.len(), 1);
        let good = ExportManifest {
            tool: "appflowy".to_string(),
            manifest_version: MANIFEST_VERSION,
            workspace_id: "ws".to_string(),
            pages: BTreeMap::from([(
                "p".to_string(),
                ManifestPage {
                    last_edited_time: "1".to_string(),
                    path: "P.md".to_string(),
                    title: "P".to_string(),
                    text_digest: Some(digest_of(b"# P")),
                },
            )]),
        };
        std::fs::write(
            dir.join(MANIFEST_FILE_NAME),
            serde_json::to_string(&good).unwrap(),
        )
        .unwrap();
        let mut warnings = Vec::new();
        assert_eq!(load_manifest(&dir, "ws", &mut warnings), good);
        assert!(warnings.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn view_last_edited_time_prefers_top_level_then_extra() {
        assert_eq!(
            view_last_edited_time(&json!({"last_edited_time": "2025-01-01T00:00:00Z"})),
            Some("2025-01-01T00:00:00Z".to_string())
        );
        assert_eq!(
            view_last_edited_time(&json!({"last_edited_time": 1735689600})),
            Some("1735689600".to_string())
        );
        assert_eq!(
            view_last_edited_time(
                &json!({"extra": "{\"is_pinned\": true, \"last_edited_time\": \"t2\"}"})
            ),
            Some("t2".to_string())
        );
        assert_eq!(view_last_edited_time(&json!({})), None);
        assert_eq!(
            view_last_edited_time(&json!({"last_edited_time": ""})),
            None
        );
        assert_eq!(
            view_last_edited_time(&json!({"last_edited_time": null})),
            None
        );
    }

    #[tokio::test]
    async fn a_second_run_fetches_every_page_and_writes_none_that_is_unchanged() {
        let server = httpmock::MockServer::start_async().await;
        let pages = [
            ("00000000-0000-4000-8000-0000000000a1", "body-p1"),
            ("00000000-0000-4000-8000-0000000000f1", "body-f1"),
            ("00000000-0000-4000-8000-0000000000a2", "body-p2"),
        ];
        let mocks = mock_page_views(&server, &pages).await;
        let client = httpmock_client(&server).await;

        let views = json!([
            {"view_id": "s1", "name": "Space", "is_space": true, "layout": 0,
             "last_edited_time": "9001", "children": [
                {"view_id": "00000000-0000-4000-8000-0000000000a1", "name": "Page1", "layout": 0, "last_edited_time": "1001", "children": []},
                {"view_id": "00000000-0000-4000-8000-0000000000f1", "name": "Folder", "layout": 0, "last_edited_time": "1002", "children": [
                    {"view_id": "00000000-0000-4000-8000-0000000000a2", "name": "Page2", "layout": 0, "last_edited_time": "1003", "children": []},
                ]},
            ]},
        ]);
        let dir = temp_export_dir("incremental");
        std::fs::create_dir_all(&dir).unwrap();

        let mut exported = Vec::new();
        let mut warnings = Vec::new();
        let mut skipped = usize::MAX;
        export_views_to_directory_stats(
            &client,
            "ws",
            views.as_array().unwrap(),
            &dir,
            &mut exported,
            &mut warnings,
            Some(&mut skipped),
            &Progress::inactive(),
        )
        .await
        .unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(exported.len(), 3);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        for mock in mocks.values() {
            mock.assert_calls_async(1).await;
        }

        let manifest: ExportManifest =
            serde_json::from_str(&std::fs::read_to_string(dir.join(MANIFEST_FILE_NAME)).unwrap())
                .unwrap();
        assert_eq!(manifest.tool, "appflowy");
        assert_eq!(manifest.manifest_version, MANIFEST_VERSION);
        assert_eq!(manifest.workspace_id, "ws");
        assert_eq!(manifest.pages.len(), 3);
        let p1 = &manifest.pages["00000000-0000-4000-8000-0000000000a1"];
        assert_eq!(p1.last_edited_time, "1001");
        assert_eq!(p1.title, "Page1");
        assert_eq!(Path::new(&p1.path), Path::new("Space").join("Page1.md"));
        let f1 = &manifest.pages["00000000-0000-4000-8000-0000000000f1"];
        assert_eq!(f1.last_edited_time, "1002");
        assert_eq!(
            Path::new(&f1.path),
            Path::new("Space").join("Folder").join("README.md")
        );
        let p2 = &manifest.pages["00000000-0000-4000-8000-0000000000a2"];
        assert_eq!(p2.last_edited_time, "1003");
        assert_eq!(
            Path::new(&p2.path),
            Path::new("Space").join("Folder").join("Page2.md")
        );

        let mut exported = Vec::new();
        let mut warnings = Vec::new();
        export_views_to_directory_stats(
            &client,
            "ws",
            views.as_array().unwrap(),
            &dir,
            &mut exported,
            &mut warnings,
            Some(&mut skipped),
            &Progress::inactive(),
        )
        .await
        .unwrap();
        assert_eq!(skipped, 3);
        assert!(exported.is_empty(), "second run must not write files");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        for mock in mocks.values() {
            mock.assert_calls_async(2).await;
        }
        assert!(std::fs::read_to_string(dir.join("Space").join("Page1.md"))
            .unwrap()
            .contains("body-p1"));
        assert!(
            std::fs::read_to_string(dir.join("Space").join("Folder").join("README.md"))
                .unwrap()
                .contains("body-f1")
        );
        assert!(
            std::fs::read_to_string(dir.join("Space").join("Folder").join("Page2.md"))
                .unwrap()
                .contains("body-p2")
        );
        let manifest: ExportManifest =
            serde_json::from_str(&std::fs::read_to_string(dir.join(MANIFEST_FILE_NAME)).unwrap())
                .unwrap();
        assert_eq!(manifest.pages.len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn an_edited_and_a_renamed_page_are_written_and_the_other_stays() {
        let server = httpmock::MockServer::start_async().await;
        let pages = [
            ("00000000-0000-4000-8000-0000000000c1", "body-keep"),
            ("00000000-0000-4000-8000-0000000000c2", "body-edit"),
            ("00000000-0000-4000-8000-0000000000c3", "body-rename"),
        ];
        let mocks = mock_page_views(&server, &pages).await;
        let client = httpmock_client(&server).await;

        let space = |children: Value| {
            json!([{"view_id": "s1", "name": "Space", "is_space": true, "layout": 0,
                    "children": children}])
        };
        let first_tree = space(json!([
            {"view_id": "00000000-0000-4000-8000-0000000000c1", "name": "Keep", "layout": 0, "last_edited_time": "1", "children": []},
            {"view_id": "00000000-0000-4000-8000-0000000000c2", "name": "Edit", "layout": 0, "last_edited_time": "10", "children": []},
            {"view_id": "00000000-0000-4000-8000-0000000000c3", "name": "Old", "layout": 0, "last_edited_time": "20", "children": []},
        ]));
        let dir = temp_export_dir("incremental-refetch");
        std::fs::create_dir_all(&dir).unwrap();
        let mut exported = Vec::new();
        let mut warnings = Vec::new();
        let mut skipped = 0usize;
        export_views_to_directory_stats(
            &client,
            "ws",
            first_tree.as_array().unwrap(),
            &dir,
            &mut exported,
            &mut warnings,
            Some(&mut skipped),
            &Progress::inactive(),
        )
        .await
        .unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(exported.len(), 3);

        mocks["00000000-0000-4000-8000-0000000000c2"]
            .delete_async()
            .await;
        let edited = [("00000000-0000-4000-8000-0000000000c2", "body-edit-again")];
        mock_page_views(&server, &edited).await;

        let second_tree = space(json!([
            {"view_id": "00000000-0000-4000-8000-0000000000c1", "name": "Keep", "layout": 0, "last_edited_time": "1", "children": []},
            {"view_id": "00000000-0000-4000-8000-0000000000c2", "name": "Edit", "layout": 0, "last_edited_time": "11", "children": []},
            {"view_id": "00000000-0000-4000-8000-0000000000c3", "name": "New", "layout": 0, "last_edited_time": "20", "children": []},
        ]));
        let mut exported = Vec::new();
        let mut warnings = Vec::new();
        export_views_to_directory_stats(
            &client,
            "ws",
            second_tree.as_array().unwrap(),
            &dir,
            &mut exported,
            &mut warnings,
            Some(&mut skipped),
            &Progress::inactive(),
        )
        .await
        .unwrap();
        assert_eq!(skipped, 1, "only 'keep' is unchanged");
        assert_eq!(exported.len(), 2, "edited and renamed pages re-written");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert!(std::fs::read_to_string(dir.join("Space").join("Edit.md"))
            .unwrap()
            .contains("body-edit-again"));
        assert!(dir.join("Space").join("New.md").is_file());
        assert!(
            dir.join("Space").join("Old.md").is_file(),
            "stale file must not be deleted"
        );

        let manifest: ExportManifest =
            serde_json::from_str(&std::fs::read_to_string(dir.join(MANIFEST_FILE_NAME)).unwrap())
                .unwrap();
        assert_eq!(
            manifest.pages["00000000-0000-4000-8000-0000000000c1"].last_edited_time,
            "1"
        );
        assert_eq!(
            manifest.pages["00000000-0000-4000-8000-0000000000c2"].last_edited_time,
            "11"
        );
        assert_eq!(
            manifest.pages["00000000-0000-4000-8000-0000000000c3"].title,
            "New"
        );
        assert_eq!(
            Path::new(&manifest.pages["00000000-0000-4000-8000-0000000000c3"].path),
            Path::new("Space").join("New.md")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_name_windows_reserves_gets_an_underscore() {
        for (name, expected) in [
            ("CON", "CON_"),
            ("nul", "nul_"),
            ("Com1", "Com1_"),
            ("LPT9.notes", "LPT9_.notes"),
            ("aux .txt", "aux _.txt"),
            ("COM0", "COM0"),
            ("COM10", "COM10"),
            ("CONTACTS", "CONTACTS"),
            ("my CON", "my CON"),
            ("CON (2)", "CON (2)"),
            ("", ""),
        ] {
            assert_eq!(allowed_on_windows(name), expected, "{name}");
        }
    }
}
