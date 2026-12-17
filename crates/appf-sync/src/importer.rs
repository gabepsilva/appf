use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use appf_core::Method;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use uuid::Uuid;

use appf_core::client::path_segment;
use appf_core::local_file::{
    check_untrusted_file, missing_hard_link_check_warning, read_untrusted_file, Refused,
    CHECKS_HARD_LINKS,
};
use appf_core::markdown::{parse_markdown_to_blocks, Block};
use appf_core::mention_lookup::Mentions;
use appf_core::{AppFlowyClient, Ctx, Error, Result};

use crate::progress::Progress;

const MARKDOWN_SUFFIXES: [&str; 2] = [".md", ".markdown"];
const ONE_FILE_SUFFIXES: [&str; 3] = [".md", ".markdown", ".txt"];
const INDEX_FILENAMES: [&str; 2] = ["readme.md", "index.md"];
const IGNORED_DIRECTORIES: [&str; 7] = [
    ".git",
    ".hg",
    ".svn",
    ".idea",
    ".vscode",
    "node_modules",
    "__pycache__",
];

const MAX_CONCURRENT_UPLOADS: usize = 8;

const MAX_CONCURRENT_PAGE_CREATES: usize = 4;

#[derive(Debug, Clone, Serialize)]
pub struct ImportError {
    pub path: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UploadedAsset {
    pub source_path: String,
    pub markdown_url: String,
    pub caption: String,
    pub page_view_id: String,
    pub file_id: Value,
    pub url: Value,
    pub content_type: String,
    pub content_length: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatedPage {
    pub title: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub source_path: String,
    pub view_id: String,
    pub collab_id: String,
    pub parent_view_id: String,
    pub block_count: usize,
    pub asset_count: usize,
    pub page: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportSummary {
    pub root_page: Option<CreatedPage>,
    pub created_page_count: usize,
    pub uploaded_asset_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub created_pages: Vec<CreatedPage>,
    pub uploaded_assets: Vec<UploadedAsset>,
    pub warnings: Vec<String>,
    pub errors: Vec<ImportError>,
}

pub struct MarkdownImporter {
    pub client: AppFlowyClient,
    pub workspace_id: String,
    pub created_pages: Vec<CreatedPage>,
    pub uploaded_assets: Vec<UploadedAsset>,
    pub warnings: Vec<String>,
    pub errors: Vec<ImportError>,
    progress: Option<ImportProgress>,
    asset_root: Option<PathBuf>,
}

struct ImportProgress {
    reporter: Progress,
    done: usize,
    total: usize,
}

impl MarkdownImporter {
    pub fn new(client: AppFlowyClient, workspace_id: impl Into<String>) -> Self {
        Self {
            client,
            workspace_id: workspace_id.into(),
            created_pages: Vec::new(),
            uploaded_assets: Vec::new(),
            warnings: Vec::new(),
            errors: Vec::new(),
            progress: None,
            asset_root: None,
        }
    }

    async fn workspace_request(
        &self,
        method: Method,
        rest: &[&str],
        params: Option<&[(&str, String)]>,
        payload: Option<Value>,
    ) -> Result<Value> {
        let mut path = format!("/api/workspace/{}", path_segment(&self.workspace_id)?);
        for part in rest {
            path.push('/');
            path.push_str(&path_segment(part)?);
        }
        self.client.request(method, &path, params, payload).await
    }

    pub fn set_progress(&mut self, reporter: Progress) {
        if reporter.is_active() {
            self.progress = Some(ImportProgress {
                reporter,
                done: 0,
                total: 0,
            });
        }
    }

    async fn tick_progress(&mut self) {
        let Some(progress) = &mut self.progress else {
            return;
        };
        progress.done += 1;
        progress
            .reporter
            .report(progress.done, progress.total, "importing")
            .await;
    }

    pub async fn import_file(
        &mut self,
        file_path: &str,
        parent_view_id: &str,
        title: Option<&str>,
        upload_assets: bool,
    ) -> Result<ImportSummary> {
        if is_symlink(expand_tilde(file_path)).await {
            return Err(Error::Validation(format!(
                "Markdown file is a symbolic link and was not imported: {file_path}"
            )));
        }
        let path = resolve_user_path(file_path).await?;
        if !path.is_file() {
            return Err(Error::Validation(format!(
                "Markdown file does not exist: {}",
                path.display()
            )));
        }
        if !ONE_FILE_SUFFIXES.contains(&lowercase_suffix(&path).as_str()) {
            return Err(Error::Validation(format!(
                "File is not a Markdown or text file: {}",
                path.display()
            )));
        }

        let title = match title.filter(|t| !t.is_empty()) {
            Some(t) => t.to_string(),
            None => path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        self.asset_root = Some(canonical_dir(path.parent().unwrap_or(&path)).await?);
        let (checked, folder) = (path.clone(), self.asset_root.clone());
        let check =
            tokio::task::spawn_blocking(move || check_untrusted_file(&checked, folder.as_deref()))
                .await;
        if let Ok(Err(refused)) = check {
            if !refused.is_read_failure() {
                return Err(Error::Validation(format!(
                    "Markdown file was not imported: {} ({refused})",
                    path.display()
                )));
            }
        }
        let page = self
            .create_markdown_page(
                &path,
                parent_view_id,
                &title,
                upload_assets,
                "markdown_file",
            )
            .await;
        Ok(self.summary(page))
    }

    pub async fn import_directory(
        &mut self,
        directory_path: &str,
        parent_view_id: &str,
        upload_assets: bool,
    ) -> Result<ImportSummary> {
        let path = resolve_user_path(directory_path).await?;
        if !path.is_dir() {
            return Err(Error::Validation(format!(
                "Markdown directory does not exist: {}",
                path.display()
            )));
        }

        self.asset_root = Some(canonical_dir(&path).await?);

        let root = path.clone();
        let (markdown_dirs, skipped_symlinks) =
            tokio::task::spawn_blocking(move || markdown_subtree_dirs(&root))
                .await
                .unwrap_or_default();
        for link in skipped_symlinks {
            self.warnings.push(format!(
                "Skipped symbolic link, not imported: {}",
                link.display()
            ));
        }
        if !markdown_dirs.contains(&path) {
            self.warnings.push(format!(
                "No Markdown files found under {}; nothing was imported.",
                path.display()
            ));
            return Ok(self.summary(None));
        }

        if let Some(progress) = &mut self.progress {
            let root = path.clone();
            progress.total = tokio::task::spawn_blocking(move || count_markdown_files(&root))
                .await
                .unwrap_or(0);
        }

        let root_page = self
            .import_directory_tree(&path, parent_view_id, upload_assets, &markdown_dirs)
            .await;
        Ok(self.summary(root_page))
    }

    fn import_directory_tree<'a>(
        &'a mut self,
        directory_path: &'a Path,
        parent_view_id: &'a str,
        upload_assets: bool,
        markdown_dirs: &'a HashSet<PathBuf>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<CreatedPage>> + Send + 'a>> {
        Box::pin(async move {
            let scan_root = directory_path.to_path_buf();
            let (index_file, markdown_files, child_dirs, _) =
                tokio::task::spawn_blocking(move || scan_dir(&scan_root))
                    .await
                    .unwrap_or_else(|_| (None, Vec::new(), Vec::new(), Vec::new()));
            let view_id = Uuid::new_v4().to_string();
            let collab_id = view_id.clone();
            let mut blocks: Vec<Block> = Vec::new();
            let mut asset_count = 0usize;

            if let Some(index_file) = &index_file {
                let content = self.read_markdown(index_file).await;
                let before = self.uploaded_assets.len();
                let markdown_dir = index_file.parent().unwrap_or(directory_path);
                blocks = self
                    .parse_markdown_with_uploads(&content, markdown_dir, &view_id, upload_assets)
                    .await;
                asset_count = self.uploaded_assets.len() - before;
            }

            let title = directory_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let page = self
                .create_page(
                    parent_view_id,
                    &title,
                    blocks,
                    &view_id,
                    &collab_id,
                    directory_path,
                    "folder",
                    asset_count,
                )
                .await?;
            let page_view_id = page.view_id.clone();
            if index_file.is_some() {
                self.tick_progress().await;
            }

            let sibling_files: Vec<PathBuf> = markdown_files
                .iter()
                .filter(|p| index_file.as_ref() != Some(*p))
                .cloned()
                .collect();
            self.create_sibling_markdown_pages(&sibling_files, &page_view_id, upload_assets)
                .await;

            for child_dir in &child_dirs {
                if !markdown_dirs.contains(child_dir) {
                    continue;
                }
                self.import_directory_tree(child_dir, &page_view_id, upload_assets, markdown_dirs)
                    .await;
            }

            Some(page)
        })
    }

    async fn create_markdown_page(
        &mut self,
        markdown_path: &Path,
        parent_view_id: &str,
        title: &str,
        upload_assets: bool,
        page_kind: &str,
    ) -> Option<CreatedPage> {
        let view_id = Uuid::new_v4().to_string();
        let collab_id = view_id.clone();
        let content = self.read_markdown_checked(markdown_path).await?;
        let before = self.uploaded_assets.len();
        let markdown_dir = markdown_path.parent().unwrap_or(markdown_path);
        let mut blocks = self
            .parse_markdown_with_uploads(&content, markdown_dir, &view_id, upload_assets)
            .await;
        let lookup = Ctx::for_client(self.client.clone(), &self.workspace_id);
        let mut mentions = Mentions::new(&lookup, &self.workspace_id, Some(&view_id));
        for kept in mentions.resolve_or_keep_as_text(&mut blocks).await {
            self.warnings.push(format!(
                "Mention kept as plain text in {}: {} ({})",
                markdown_path.display(),
                kept.text,
                kept.reason
            ));
        }
        let page = self
            .create_page(
                parent_view_id,
                title,
                blocks,
                &view_id,
                &collab_id,
                markdown_path,
                page_kind,
                self.uploaded_assets.len() - before,
            )
            .await?;
        if let Err(e) = mentions.tell_the_people(None, false).await {
            self.warnings.push(format!(
                "The page of {} was imported, but the server was not told about the members it mentions, so they may not see the mention: {e}",
                markdown_path.display()
            ));
        }
        Some(page)
    }

    async fn create_sibling_markdown_pages(
        &mut self,
        markdown_files: &[PathBuf],
        parent_view_id: &str,
        upload_assets: bool,
    ) {
        if markdown_files.is_empty() {
            return;
        }
        if let [path] = markdown_files {
            let title = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.create_markdown_page(path, parent_view_id, &title, upload_assets, "markdown_file")
                .await;
            self.tick_progress().await;
            return;
        }

        let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_PAGE_CREATES));
        let mut tasks: JoinSet<(usize, Option<CreatedPage>, MarkdownImporter)> = JoinSet::new();
        for (index, path) in markdown_files.iter().enumerate() {
            let client = self.client.clone();
            let workspace_id = self.workspace_id.clone();
            let parent_view_id = parent_view_id.to_string();
            let title = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let path = path.clone();
            let semaphore = Arc::clone(&semaphore);
            let asset_root = self.asset_root.clone();
            tasks.spawn(async move {
                let mut sub = MarkdownImporter::new(client, workspace_id);
                sub.asset_root = asset_root;
                let page = match semaphore.acquire_owned().await {
                    Ok(_permit) => {
                        sub.create_markdown_page(
                            &path,
                            &parent_view_id,
                            &title,
                            upload_assets,
                            "markdown_file",
                        )
                        .await
                    }
                    Err(e) => {
                        sub.errors.push(ImportError {
                            path: path.display().to_string(),
                            error: format!("page-create semaphore closed: {e}"),
                        });
                        None
                    }
                };
                (index, page, sub)
            });
        }

        let mut outcomes: Vec<Option<(Option<CreatedPage>, MarkdownImporter)>> = Vec::new();
        outcomes.resize_with(markdown_files.len(), || None);
        let mut completion_rank: Vec<usize> = vec![usize::MAX; markdown_files.len()];
        let mut completed = 0usize;
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((index, page, sub)) => {
                    completion_rank[index] = completed;
                    outcomes[index] = Some((page, sub));
                }
                Err(join_error) => {
                    self.errors.push(ImportError {
                        path: format!("page-create task under {parent_view_id}"),
                        error: join_error.to_string(),
                    });
                }
            }
            completed += 1;
            self.tick_progress().await;
        }

        let mut indexed_view_ids: Vec<(usize, String)> = Vec::new();
        for (index, outcome) in outcomes.into_iter().enumerate() {
            let Some((page, mut sub)) = outcome else {
                continue;
            };
            self.uploaded_assets.append(&mut sub.uploaded_assets);
            self.warnings.append(&mut sub.warnings);
            self.errors.append(&mut sub.errors);
            self.created_pages.append(&mut sub.created_pages);
            if let Some(page) = page {
                indexed_view_ids.push((index, page.view_id));
            }
        }

        let desired: Vec<String> = indexed_view_ids.iter().map(|(_, id)| id.clone()).collect();
        let mut by_completion = indexed_view_ids;
        by_completion.sort_by_key(|(index, _)| completion_rank[*index]);
        let completion_order: Vec<String> = by_completion.into_iter().map(|(_, id)| id).collect();
        if completion_order != desired {
            self.correct_sibling_order(parent_view_id, &desired).await;
        }
    }

    async fn correct_sibling_order(&mut self, parent_view_id: &str, desired: &[String]) {
        if desired.len() < 2 {
            return;
        }
        let params = [
            ("depth", "1".to_string()),
            ("root_view_id", parent_view_id.to_string()),
        ];
        let data = match self
            .workspace_request(Method::GET, &["folder"], Some(&params), None)
            .await
        {
            Ok(data) => data,
            Err(e) => {
                self.errors.push(ImportError {
                    path: format!("sibling order check under {parent_view_id}"),
                    error: e.to_string(),
                });
                return;
            }
        };
        let created: HashSet<&str> = desired.iter().map(String::as_str).collect();
        let actual: Vec<String> = data
            .get("children")
            .and_then(Value::as_array)
            .map(|children| {
                children
                    .iter()
                    .filter_map(|child| child.get("view_id").and_then(Value::as_str))
                    .filter(|id| created.contains(id))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        for action in plan_order_correction(&actual, desired) {
            let payload = json!({
                "new_parent_view_id": parent_view_id,
                "prev_view_id": action.prev_view_id,
            });
            if let Err(e) = self
                .workspace_request(
                    Method::POST,
                    &["page-view", &action.view_id, "move"],
                    None,
                    Some(payload),
                )
                .await
            {
                self.errors.push(ImportError {
                    path: format!(
                        "sibling reorder of {} under {parent_view_id}",
                        action.view_id
                    ),
                    error: e.to_string(),
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_page(
        &mut self,
        parent_view_id: &str,
        title: &str,
        blocks: Vec<Block>,
        view_id: &str,
        collab_id: &str,
        source_path: &Path,
        page_kind: &str,
        asset_count: usize,
    ) -> Option<CreatedPage> {
        let block_count = blocks.len();
        let payload = json!({
            "parent_view_id": parent_view_id,
            "layout": 0,
            "name": title,
            "page_data": {
                "type": "page",
                "children": blocks,
            },
            "view_id": view_id,
            "collab_id": collab_id,
        });
        let body = match self
            .workspace_request(Method::POST, &["page-view"], None, Some(payload))
            .await
        {
            Ok(body) => body,
            Err(e) => {
                self.errors.push(ImportError {
                    path: source_path.display().to_string(),
                    error: e.to_string(),
                });
                return None;
            }
        };
        let page = body.get("data").cloned().unwrap_or(body);
        let entry = CreatedPage {
            title: title.to_string(),
            ty: page_kind.to_string(),
            source_path: source_path.display().to_string(),
            view_id: view_id.to_string(),
            collab_id: collab_id.to_string(),
            parent_view_id: parent_view_id.to_string(),
            block_count,
            asset_count,
            page,
        };
        self.created_pages.push(entry.clone());
        Some(entry)
    }

    async fn parse_markdown_with_uploads(
        &mut self,
        content: &str,
        markdown_dir: &Path,
        page_view_id: &str,
        upload_assets: bool,
    ) -> Vec<Block> {
        let (blocks, references) = parse_with_image_references(content);
        if !upload_assets {
            return blocks;
        }
        let url_map = match self
            .upload_page_assets(references, markdown_dir, page_view_id)
            .await
        {
            Ok(url_map) => url_map,
            Err(e) => {
                self.errors.push(ImportError {
                    path: markdown_dir.display().to_string(),
                    error: e.to_string(),
                });
                return blocks;
            }
        };
        if url_map.is_empty() {
            return blocks;
        }
        let mut resolver = |url: &str, _caption: &str| -> String {
            url_map.get(url).cloned().unwrap_or_else(|| url.to_string())
        };
        parse_markdown_to_blocks(content, Some(&mut resolver))
    }

    async fn upload_page_assets(
        &mut self,
        references: Vec<(String, String)>,
        markdown_dir: &Path,
        page_view_id: &str,
    ) -> Result<HashMap<String, String>> {
        let mut seen_local = HashSet::new();
        let mut local_urls: Vec<String> = Vec::new();
        for (url, _) in &references {
            if !is_remote_url(url) && seen_local.insert(url.clone()) {
                local_urls.push(url.clone());
            }
        }
        let resolved =
            resolve_local_assets(markdown_dir, self.asset_root.clone(), &local_urls).await?;

        struct PendingAsset {
            path: PathBuf,
            markdown_url: String,
            caption: String,
        }
        let mut pending: Vec<PendingAsset> = Vec::new();
        let mut path_to_slot: HashMap<PathBuf, usize> = HashMap::new();
        let mut url_to_slot: HashMap<String, usize> = HashMap::new();

        for (url, caption) in references {
            if is_remote_url(&url) {
                continue;
            }
            let path = match resolved.get(&url) {
                Some(path) => path.clone(),
                None => {
                    self.warnings.push(format!(
                        "Image not found inside the import folder: {} in {}",
                        url,
                        markdown_dir.display()
                    ));
                    continue;
                }
            };
            if url_to_slot.contains_key(&url) {
                continue;
            }
            let slot = match path_to_slot.get(&path) {
                Some(&slot) => slot,
                None => {
                    pending.push(PendingAsset {
                        path: path.clone(),
                        markdown_url: url.clone(),
                        caption,
                    });
                    path_to_slot.insert(path, pending.len() - 1);
                    pending.len() - 1
                }
            };
            url_to_slot.insert(url, slot);
        }

        struct UploadOk {
            upload: Value,
            content_type: String,
            content_length: usize,
        }

        let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_UPLOADS));
        let mut tasks: JoinSet<(usize, Result<UploadOk>)> = JoinSet::new();
        for (slot, asset) in pending.iter().enumerate() {
            let client = self.client.clone();
            let workspace_id = self.workspace_id.clone();
            let parent_dir = page_view_id.to_string();
            let path = asset.path.clone();
            let folder = self.asset_root.clone();
            let semaphore = Arc::clone(&semaphore);
            tasks.spawn(async move {
                let result = async {
                    let _permit = semaphore
                        .acquire_owned()
                        .await
                        .map_err(|e| Error::Other(format!("upload semaphore closed: {e}")))?;
                    let content = read_image(path.clone(), folder).await?;
                    let content_type = mime_guess::from_path(&path)
                        .first()
                        .map(|m| m.essence_str().to_string())
                        .unwrap_or_else(|| "application/octet-stream".to_string());
                    let upload = client
                        .upload_file_blob_v1(&workspace_id, &parent_dir, &content, &content_type)
                        .await?;
                    Ok(UploadOk {
                        upload,
                        content_type,
                        content_length: content.len(),
                    })
                }
                .await;
                (slot, result)
            });
        }

        let mut results: Vec<Option<UploadOk>> = Vec::new();
        results.resize_with(pending.len(), || None);
        let mut failed: Vec<(usize, String)> = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((slot, Ok(ok))) => results[slot] = Some(ok),
                Ok((slot, Err(e))) => failed.push((slot, e.to_string())),
                Err(join_error) => {
                    failed.push((usize::MAX, join_error.to_string()));
                }
            }
        }
        failed.sort_by_key(|(slot, _)| *slot);
        for (slot, error) in failed {
            let path = if slot < pending.len() {
                pending[slot].path.display().to_string()
            } else {
                format!("upload task (page {page_view_id})")
            };
            self.errors.push(ImportError { path, error });
        }

        let mut uploaded_url: Vec<Option<String>> = Vec::new();
        uploaded_url.resize_with(pending.len(), || None);
        for (slot, result) in results.into_iter().enumerate() {
            let Some(ok) = result else { continue };
            let asset = &pending[slot];
            uploaded_url[slot] = ok
                .upload
                .get("url")
                .and_then(Value::as_str)
                .map(str::to_string);
            self.uploaded_assets.push(UploadedAsset {
                source_path: asset.path.display().to_string(),
                markdown_url: asset.markdown_url.clone(),
                caption: asset.caption.clone(),
                page_view_id: page_view_id.to_string(),
                file_id: ok.upload.get("file_id").cloned().unwrap_or(Value::Null),
                url: ok.upload.get("url").cloned().unwrap_or(Value::Null),
                content_type: ok.content_type,
                content_length: ok.content_length,
            });
        }

        let mut url_map = HashMap::with_capacity(url_to_slot.len());
        for (url, &slot) in &url_to_slot {
            if let Some(Some(uploaded)) = uploaded_url.get(slot) {
                url_map.insert(url.clone(), uploaded.clone());
            }
        }
        Ok(url_map)
    }

    async fn read_markdown(&mut self, path: &Path) -> String {
        self.read_markdown_checked(path).await.unwrap_or_default()
    }

    async fn read_markdown_checked(&mut self, path: &Path) -> Option<String> {
        let owned = path.to_path_buf();
        let folder = self.asset_root.clone();
        let read =
            tokio::task::spawn_blocking(move || read_untrusted_file(&owned, folder.as_deref()))
                .await;
        let read = read.unwrap_or_else(|join_error| {
            Err(Refused::Unreadable(std::io::Error::other(join_error)))
        });
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(Refused::Unreadable(e)) => {
                self.warnings.push(format!(
                    "Failed to read Markdown file, imported as empty: {} ({})",
                    path.display(),
                    e
                ));
                return Some(String::new());
            }
            Err(refused) => {
                self.warnings.push(format!(
                    "Skipped Markdown file, not imported: {} ({refused})",
                    path.display()
                ));
                return None;
            }
        };
        let bytes = strip_bom(&bytes);
        match String::from_utf8(bytes.to_vec()) {
            Ok(text) => Some(text),
            Err(_) => {
                self.warnings.push(format!(
                    "File is not valid UTF-8, decoded with replacement: {}",
                    path.display()
                ));
                Some(String::from_utf8_lossy(bytes).into_owned())
            }
        }
    }

    fn summary(&self, root_page: Option<CreatedPage>) -> ImportSummary {
        let warnings = warnings_of_the_run(&self.warnings, CHECKS_HARD_LINKS);
        ImportSummary {
            root_page,
            created_page_count: self.created_pages.len(),
            uploaded_asset_count: self.uploaded_assets.len(),
            error_count: self.errors.len(),
            warning_count: warnings.len(),
            created_pages: self.created_pages.clone(),
            uploaded_assets: self.uploaded_assets.clone(),
            warnings,
            errors: self.errors.clone(),
        }
    }
}

fn warnings_of_the_run(found: &[String], checks_hard_links: bool) -> Vec<String> {
    let missing = missing_hard_link_check_warning(checks_hard_links).map(str::to_string);
    found.iter().cloned().chain(missing).collect()
}

fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

fn lowercase_suffix(path: &Path) -> String {
    path.extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

fn expand_tilde(input: &str) -> PathBuf {
    if let Some(rest) = input.strip_prefix('~') {
        if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') {
            let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
            if let Some(home) = home {
                let mut path = PathBuf::from(home);
                let rest = rest.trim_start_matches(['/', '\\']);
                if !rest.is_empty() {
                    path.push(rest);
                }
                return path;
            }
        }
    }
    PathBuf::from(input)
}

#[cfg(test)]
mod blocking_probe {
    use std::sync::atomic::{AtomicU64, Ordering};

    pub static USER_PATH: AtomicU64 = AtomicU64::new(0);
    pub static LOCAL_ASSET: AtomicU64 = AtomicU64::new(0);

    pub fn thread_hash() -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::thread::current().id().hash(&mut hasher);
        hasher.finish()
    }

    pub fn record(slot: &AtomicU64) {
        slot.store(thread_hash(), Ordering::SeqCst);
    }
}

fn resolve_user_path_blocking(input: &str) -> PathBuf {
    let expanded = expand_tilde(input);
    match fs::canonicalize(&expanded) {
        Ok(p) => strip_verbatim_prefix(p),
        Err(_) if expanded.is_absolute() => expanded,
        Err(_) => std::env::current_dir()
            .map(|cwd| cwd.join(&expanded))
            .unwrap_or(expanded),
    }
}

async fn resolve_user_path(input: &str) -> Result<PathBuf> {
    let owned = input.to_string();
    tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        blocking_probe::record(&blocking_probe::USER_PATH);
        resolve_user_path_blocking(&owned)
    })
    .await
    .map_err(|join_error| Error::Other(format!("could not resolve path {input:?}: {join_error}")))
}

fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with(r"UNC\") => PathBuf::from(rest),
        _ => path,
    }
}

fn is_remote_url(value: &str) -> bool {
    match url::Url::parse(value) {
        Ok(parsed) => matches!(parsed.scheme(), "http" | "https" | "data" | "mailto"),
        Err(_) => false,
    }
}

async fn read_image(path: PathBuf, folder: Option<PathBuf>) -> Result<Vec<u8>> {
    let read = tokio::task::spawn_blocking(move || read_untrusted_file(&path, folder.as_deref()))
        .await
        .map_err(|join_error| Error::Other(format!("could not read an image: {join_error}")))?;
    read.map_err(|refused| match refused {
        Refused::Unreadable(error) => Error::Io(error),
        refused => Error::Validation(format!("The image was not uploaded: {refused}.")),
    })
}

async fn is_symlink(path: PathBuf) -> bool {
    tokio::task::spawn_blocking(move || {
        fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink())
    })
    .await
    .unwrap_or(true)
}

async fn canonical_dir(directory: &Path) -> Result<PathBuf> {
    let owned = directory.to_path_buf();
    let canonical = tokio::task::spawn_blocking(move || fs::canonicalize(&owned))
        .await
        .map_err(|join_error| {
            Error::Other(format!(
                "could not resolve folder {}: {join_error}",
                directory.display()
            ))
        })??;
    Ok(strip_verbatim_prefix(canonical))
}

async fn resolve_local_assets(
    markdown_dir: &Path,
    asset_root: Option<PathBuf>,
    urls: &[String],
) -> Result<HashMap<String, PathBuf>> {
    if urls.is_empty() {
        return Ok(HashMap::new());
    }
    let dir = markdown_dir.to_path_buf();
    let urls = urls.to_vec();
    tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        blocking_probe::record(&blocking_probe::LOCAL_ASSET);
        let mut resolved = HashMap::with_capacity(urls.len());
        for url in urls {
            let inside_root = asset_root
                .as_deref()
                .and_then(|root| resolve_local_asset_blocking(&dir, root, &url));
            if let Some(path) = inside_root {
                resolved.insert(url, path);
            }
        }
        resolved
    })
    .await
    .map_err(|join_error| {
        Error::Other(format!(
            "could not resolve image assets under {}: {join_error}",
            markdown_dir.display()
        ))
    })
}

fn resolve_local_asset_blocking(
    markdown_dir: &Path,
    asset_root: &Path,
    image_url: &str,
) -> Option<PathBuf> {
    let without_fragment = image_url.split(['?', '#']).next().unwrap_or_default();
    let decoded = percent_encoding::percent_decode_str(without_fragment)
        .decode_utf8_lossy()
        .replace('\\', "/");
    if decoded.is_empty() {
        return None;
    }
    let candidate = PathBuf::from(decoded);
    let candidate = if candidate.is_absolute() {
        candidate
    } else {
        markdown_dir.join(candidate)
    };
    let resolved = fs::canonicalize(candidate).ok()?;
    let resolved = strip_verbatim_prefix(resolved);
    if resolved.starts_with(asset_root) && resolved.is_file() {
        Some(resolved)
    } else {
        None
    }
}

fn is_ignored_directory(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    IGNORED_DIRECTORIES.contains(&name.as_str()) || name.starts_with('.')
}

type DirScan = (Option<PathBuf>, Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>);

fn scan_dir(directory_path: &Path) -> DirScan {
    let mut index_file: Option<PathBuf> = None;
    let mut markdown_files: Vec<PathBuf> = Vec::new();
    let mut child_dirs: Vec<PathBuf> = Vec::new();
    let mut skipped_symlinks: Vec<PathBuf> = Vec::new();
    let mut entries: Vec<PathBuf> = match fs::read_dir(directory_path) {
        Ok(rd) => rd
            .filter_map(std::result::Result::ok)
            .map(|e| e.path())
            .collect(),
        Err(_) => return (None, Vec::new(), Vec::new(), Vec::new()),
    };
    entries.sort_by_key(|p| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    for item in entries {
        let Ok(metadata) = fs::symlink_metadata(&item) else {
            continue;
        };
        let is_markdown = MARKDOWN_SUFFIXES.contains(&lowercase_suffix(&item).as_str());
        if metadata.file_type().is_symlink() {
            if is_markdown || (item.is_dir() && !is_ignored_directory(&item)) {
                skipped_symlinks.push(item);
            }
            continue;
        }
        if metadata.is_file() {
            if is_markdown {
                let name = item
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if index_file.is_none() && INDEX_FILENAMES.contains(&name.as_str()) {
                    index_file = Some(item.clone());
                }
                markdown_files.push(item);
            }
        } else if metadata.is_dir() && !is_ignored_directory(&item) {
            child_dirs.push(item);
        }
    }
    (index_file, markdown_files, child_dirs, skipped_symlinks)
}

fn markdown_subtree_dirs(root: &Path) -> (HashSet<PathBuf>, Vec<PathBuf>) {
    let mut dirs = HashSet::new();
    let mut skipped_symlinks = Vec::new();
    collect_markdown_dirs(root, &mut dirs, &mut skipped_symlinks);
    (dirs, skipped_symlinks)
}

fn count_markdown_files(root: &Path) -> usize {
    let mut total = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let (_, markdown_files, child_dirs, _) = scan_dir(&dir);
        total += markdown_files.len();
        stack.extend(child_dirs);
    }
    total
}

fn collect_markdown_dirs(
    directory_path: &Path,
    dirs: &mut HashSet<PathBuf>,
    skipped_symlinks: &mut Vec<PathBuf>,
) -> bool {
    let (_, markdown_files, child_dirs, mut symlinks) = scan_dir(directory_path);
    skipped_symlinks.append(&mut symlinks);
    let mut has_markdown = !markdown_files.is_empty();
    for child in &child_dirs {
        if collect_markdown_dirs(child, dirs, skipped_symlinks) {
            has_markdown = true;
        }
    }
    if has_markdown {
        dirs.insert(directory_path.to_path_buf());
    }
    has_markdown
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SiblingMove {
    view_id: String,
    prev_view_id: Option<String>,
}

fn plan_order_correction(actual: &[String], desired: &[String]) -> Vec<SiblingMove> {
    let exists: HashSet<&str> = actual.iter().map(String::as_str).collect();
    let wanted: Vec<&str> = desired
        .iter()
        .map(String::as_str)
        .filter(|id| exists.contains(id))
        .collect();
    if wanted.len() < 2 {
        return Vec::new();
    }
    let wanted_set: HashSet<&str> = wanted.iter().copied().collect();
    let mut current: Vec<&str> = actual
        .iter()
        .map(String::as_str)
        .filter(|id| wanted_set.contains(id))
        .collect();
    let mut moves = Vec::new();
    for (index, &id) in wanted.iter().enumerate() {
        let Some(position) = current.iter().position(|&x| x == id) else {
            continue;
        };
        if position == index {
            continue;
        }
        current.remove(position);
        current.insert(index, id);
        moves.push(SiblingMove {
            view_id: id.to_string(),
            prev_view_id: (index > 0).then(|| wanted[index - 1].to_string()),
        });
    }
    moves
}

fn parse_with_image_references(content: &str) -> (Vec<Block>, Vec<(String, String)>) {
    let mut refs = Vec::new();
    let mut resolver = |url: &str, caption: &str| -> String {
        refs.push((url.to_string(), caption.to_string()));
        url.to_string()
    };
    let blocks = parse_markdown_to_blocks(content, Some(&mut resolver));
    (blocks, refs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::sync::atomic::Ordering;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("appflowy-rs-importer-{label}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_run_without_the_hard_link_check_adds_one_warning_after_the_others() {
        let found = vec!["first".to_string(), "second".to_string()];

        let warnings = warnings_of_the_run(&found, false);

        assert_eq!(warnings[..2], found[..]);
        assert_eq!(warnings.len(), 3);
        assert!(
            warnings[2].contains("second name (hard link)"),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_run_with_the_hard_link_check_adds_no_warning() {
        assert!(warnings_of_the_run(&[], true).is_empty());
    }

    #[test]
    fn expand_tilde_leaves_plain_paths_alone() {
        assert_eq!(expand_tilde("docs/a.md"), PathBuf::from("docs/a.md"));
        assert_eq!(
            expand_tilde("~user/docs/a.md"),
            PathBuf::from("~user/docs/a.md")
        );
    }

    #[test]
    fn expand_tilde_uses_home_when_available() {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
        if home.is_none() {
            assert_eq!(expand_tilde("~/a.md"), PathBuf::from("~/a.md"));
            return;
        }
        let expanded = expand_tilde("~/a.md");
        let text = expanded.to_string_lossy().replace('\\', "/");
        assert!(text.ends_with("/a.md"), "unexpected: {text}");
        assert!(!text.starts_with('~'));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn resolve_user_path_runs_canonicalize_off_the_async_worker() {
        let dir = unique_temp_dir("resolve-user-path");
        let file = dir.join("doc.md");
        fs::write(&file, b"# doc").unwrap();

        let worker_thread = blocking_probe::thread_hash();
        let resolved = resolve_user_path(file.to_str().unwrap()).await.unwrap();
        let expected = strip_verbatim_prefix(fs::canonicalize(&file).unwrap());
        assert_eq!(resolved, expected);
        assert_ne!(
            blocking_probe::USER_PATH.load(Ordering::SeqCst),
            worker_thread,
            "canonicalize must run on a spawn_blocking thread"
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn resolve_user_path_keeps_nonexistent_relative_paths_absolute() {
        let missing = format!("definitely-missing-{}.md", Uuid::new_v4());
        let resolved = resolve_user_path(&missing).await.unwrap();
        assert!(resolved.is_absolute(), "got {}", resolved.display());
        assert_eq!(
            resolved.file_name().and_then(|n| n.to_str()),
            Some(missing.as_str())
        );
    }

    #[test]
    fn remote_url_detection_matches_python_scheme_set() {
        for url in [
            "https://example.com/a.png",
            "http://example.com/a.png",
            "HTTP://example.com/a.png",
            "data:image/png;base64,AAAA",
            "mailto:a@b.c",
        ] {
            assert!(is_remote_url(url), "{url} should be remote");
        }
        for url in [
            "assets/a.png",
            "./assets/a.png",
            "../up/a.png",
            "/abs/a.png",
            r"C:\pics\a.png",
            "ftp://example.com/a.png",
        ] {
            assert!(!is_remote_url(url), "{url} should be local");
        }
    }

    #[test]
    fn resolve_local_asset_finds_relative_file() {
        let dir = unique_temp_dir("resolve");
        fs::create_dir_all(dir.join("assets")).unwrap();
        let img = dir.join("assets").join("a b.png");
        fs::write(&img, b"png").unwrap();

        let root = strip_verbatim_prefix(fs::canonicalize(&dir).unwrap());

        let found =
            resolve_local_asset_blocking(&dir, &root, "assets/a%20b.png").expect("must resolve");
        assert!(found.is_file());

        let found = resolve_local_asset_blocking(&dir, &root, "assets/a%20b.png?v=2#frag")
            .expect("must resolve");
        assert!(found.is_file());

        assert!(resolve_local_asset_blocking(&dir, &root, "assets/missing.png").is_none());
        assert!(resolve_local_asset_blocking(&dir, &root, "").is_none());

        fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn resolve_local_assets_runs_canonicalize_off_the_async_worker() {
        let dir = unique_temp_dir("resolve-off-worker");
        fs::write(dir.join("a.png"), b"png").unwrap();

        let worker_thread = blocking_probe::thread_hash();
        let urls = ["a.png".to_string(), "missing.png".to_string()];
        let root = strip_verbatim_prefix(fs::canonicalize(&dir).unwrap());
        let resolved = resolve_local_assets(&dir, Some(root), &urls).await.unwrap();
        assert!(resolved.get("a.png").expect("resolved").is_file());
        assert!(!resolved.contains_key("missing.png"));
        assert_ne!(
            blocking_probe::LOCAL_ASSET.load(Ordering::SeqCst),
            worker_thread,
            "canonicalize/is_file must run on a spawn_blocking thread"
        );

        fs::remove_dir_all(&dir).ok();
    }

    struct Tree {
        root: PathBuf,
    }

    impl Tree {
        fn build() -> Self {
            let root = unique_temp_dir("scan");
            fs::write(root.join("readme.md"), "# index").unwrap();
            fs::write(root.join("b.md"), "b").unwrap();
            fs::write(root.join("A.MD"), "a").unwrap();
            fs::write(root.join("pic.png"), "png").unwrap();
            let sub = root.join("sub");
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join("x.markdown"), "x").unwrap();
            let assets = root.join("assets");
            fs::create_dir_all(&assets).unwrap();
            fs::write(assets.join("only.png"), "png").unwrap();
            let hidden = root.join(".hidden");
            fs::create_dir_all(&hidden).unwrap();
            fs::write(hidden.join("y.md"), "y").unwrap();
            let ignored = root.join("node_modules");
            fs::create_dir_all(&ignored).unwrap();
            fs::write(ignored.join("z.md"), "z").unwrap();
            let container = root.join("container");
            fs::create_dir_all(container.join("node_modules")).unwrap();
            fs::write(container.join("node_modules").join("z.md"), "z").unwrap();
            Self { root }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).ok();
        }
    }

    fn names(paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|p| {
                p.file_name()
                    .unwrap_or(OsStr::new(""))
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    #[test]
    fn scan_dir_sorts_and_classifies_entries() {
        let tree = Tree::build();
        let (index, markdown_files, child_dirs, _) = scan_dir(&tree.root);
        assert_eq!(index.as_deref().unwrap().file_name().unwrap(), "readme.md");
        assert_eq!(names(&markdown_files), vec!["A.MD", "b.md", "readme.md"]);
        assert_eq!(names(&child_dirs), vec!["assets", "container", "sub"]);
    }

    #[test]
    fn markdown_subtree_dirs_skips_asset_only_and_ignored_dirs() {
        let tree = Tree::build();
        let (dirs, _) = markdown_subtree_dirs(&tree.root);
        assert!(dirs.contains(&tree.root));
        assert!(!dirs.contains(&tree.root.join("assets")));
        assert!(dirs.contains(&tree.root.join("sub")));
        assert!(!dirs.contains(&tree.root.join("container")));
        assert!(markdown_subtree_dirs(&tree.root.join("node_modules"))
            .0
            .contains(&tree.root.join("node_modules")));
    }

    fn urls(content: &str) -> Vec<String> {
        parse_with_image_references(content)
            .1
            .into_iter()
            .map(|(url, _)| url)
            .collect()
    }

    #[test]
    fn scan_collects_full_line_and_inline_images() {
        let content =
            "![full](a.png)\n\ntext with ![inline](b.png) and more\n![also](c.png) after text\n";
        assert_eq!(urls(content), vec!["a.png", "b.png", "c.png"]);
    }

    #[test]
    fn scan_covers_images_in_every_container_line_type() {
        let content = concat!(
            "# Heading ![head](head.png)\n",
            "- bullet ![list](list.png)\n",
            "- [ ] todo ![todo](todo.png)\n",
            "1. ordered ![ord](ord.png)\n",
            "> quote ![q](q.png)\n",
        );
        let mut got = urls(content);
        got.sort();
        assert_eq!(
            got,
            vec!["head.png", "list.png", "ord.png", "q.png", "todo.png"]
        );
    }

    #[test]
    fn scan_skips_regions_the_parser_never_resolves() {
        let content = concat!(
            "---\nmeta: ![fm](fm.png)\n---\n",
            "```\n![code](code.png)\n```\n",
            "$$ ![math-inline](mi.png) $$\n",
            "$$\n![math](m.png)\n$$\n",
            "| ![tbl](t.png) |\n| --- |\n| ![tbl2](t2.png) |\n",
            "---\n",
            "![kept](keep.png)\n"
        );
        assert_eq!(urls(content), vec!["keep.png"]);
    }

    #[test]
    fn scan_matches_parser_gating_for_edge_lines() {
        let content = "#no-space ![x](x.png)";
        assert_eq!(urls(content), vec!["x.png"]);
    }

    #[test]
    fn summary_serializes_with_python_field_names() {
        let summary = ImportSummary {
            root_page: None,
            created_page_count: 0,
            uploaded_asset_count: 0,
            error_count: 1,
            warning_count: 0,
            created_pages: vec![],
            uploaded_assets: vec![],
            warnings: vec![],
            errors: vec![ImportError {
                path: "p".into(),
                error: "e".into(),
            }],
        };
        let value = serde_json::to_value(&summary).unwrap();
        let obj = value.as_object().unwrap();
        for key in [
            "root_page",
            "created_page_count",
            "uploaded_asset_count",
            "error_count",
            "warning_count",
            "created_pages",
            "uploaded_assets",
            "warnings",
            "errors",
        ] {
            assert!(obj.contains_key(key), "missing key {key}");
        }
        assert_eq!(obj.len(), 9);
        assert_eq!(value["root_page"], Value::Null);
        assert_eq!(value["errors"][0]["path"], "p");
        assert_eq!(value["errors"][0]["error"], "e");
    }

    #[test]
    fn created_page_uses_type_key() {
        let page = CreatedPage {
            title: "t".into(),
            ty: "folder".into(),
            source_path: "s".into(),
            view_id: "v".into(),
            collab_id: "v".into(),
            parent_view_id: "p".into(),
            block_count: 0,
            asset_count: 0,
            page: Value::Null,
        };
        let value = serde_json::to_value(&page).unwrap();
        assert_eq!(value["type"], "folder");
        assert!(value.get("ty").is_none());
    }

    #[tokio::test]
    async fn read_markdown_strips_bom_and_decodes_lossy() {
        let dir = unique_temp_dir("read");
        let mut importer =
            MarkdownImporter::new(AppFlowyClient::new(None, None, "http://127.0.0.1:1"), "ws");

        let bom_path = dir.join("bom.md");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("# hi".as_bytes());
        fs::write(&bom_path, &bytes).unwrap();
        assert_eq!(importer.read_markdown(&bom_path).await, "# hi");

        let bad_path = dir.join("bad.md");
        fs::write(&bad_path, [0x66, 0x6F, 0xC3, 0x28]).unwrap();
        let text = importer.read_markdown(&bad_path).await;
        assert!(text.contains('\u{FFFD}'));
        assert_eq!(importer.warnings.len(), 1);
        assert!(importer.warnings[0].starts_with("File is not valid UTF-8"));

        fs::remove_dir_all(&dir).ok();
    }

    fn str_ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn apply_moves(actual: &[String], moves: &[SiblingMove]) -> Vec<String> {
        let mut current = actual.to_vec();
        for action in moves {
            current.retain(|id| id != &action.view_id);
            let position = match &action.prev_view_id {
                None => 0,
                Some(prev) => current
                    .iter()
                    .position(|id| id == prev)
                    .map(|p| p + 1)
                    .unwrap_or(current.len()),
            };
            current.insert(position, action.view_id.clone());
        }
        current
    }

    #[test]
    fn order_correction_is_empty_when_already_ordered() {
        let desired = str_ids(&["a", "b", "c"]);
        assert!(plan_order_correction(&desired, &desired).is_empty());
    }

    #[test]
    fn order_correction_moves_single_misplaced_page_once() {
        let desired = str_ids(&["a", "b", "c"]);
        let actual = str_ids(&["b", "a", "c"]);
        let moves = plan_order_correction(&actual, &desired);
        assert_eq!(
            moves,
            vec![SiblingMove {
                view_id: "a".into(),
                prev_view_id: None,
            }]
        );
        assert_eq!(apply_moves(&actual, &moves), desired);
    }

    #[test]
    fn order_correction_skips_in_order_prefixes() {
        let desired = str_ids(&["a", "b", "c", "d", "e"]);
        let actual = str_ids(&["a", "b", "c", "e", "d"]);
        let moves = plan_order_correction(&actual, &desired);
        assert_eq!(
            moves,
            vec![SiblingMove {
                view_id: "d".into(),
                prev_view_id: Some("c".into()),
            }]
        );
        assert_eq!(apply_moves(&actual, &moves), desired);
    }

    #[test]
    fn order_correction_reversed_order_needs_n_minus_one_moves() {
        let desired = str_ids(&["a", "b", "c", "d", "e", "f", "g", "h"]);
        let actual: Vec<String> = desired.iter().rev().cloned().collect();
        let moves = plan_order_correction(&actual, &desired);
        assert_eq!(moves.len(), desired.len() - 1);
        assert_eq!(moves[0].prev_view_id, None);
        assert_eq!(apply_moves(&actual, &moves), desired);
    }

    #[test]
    fn order_correction_converges_for_scrambled_orders() {
        let desired = str_ids(&["a", "b", "c", "d", "e"]);
        for actual_strs in [
            &["a", "c", "b", "e", "d"][..],
            &["e", "d", "c", "b", "a"][..],
            &["b", "c", "d", "e", "a"][..],
            &["c", "a", "e", "b", "d"][..],
            &["d", "e", "a", "b", "c"][..],
        ] {
            let actual = str_ids(actual_strs);
            let moves = plan_order_correction(&actual, &desired);
            assert!(
                moves.len() < desired.len(),
                "never more than n - 1 moves: {actual:?} -> {moves:?}"
            );
            assert_eq!(apply_moves(&actual, &moves), desired, "for {actual:?}");
        }
    }

    #[test]
    fn order_correction_skips_pages_missing_from_actual() {
        let desired = str_ids(&["a", "b", "c"]);
        let actual = str_ids(&["c", "a"]);
        let moves = plan_order_correction(&actual, &desired);
        assert_eq!(
            moves,
            vec![SiblingMove {
                view_id: "a".into(),
                prev_view_id: None,
            }]
        );
        assert_eq!(apply_moves(&actual, &moves), str_ids(&["a", "c"]));

        let actual = str_ids(&["b"]);
        assert!(plan_order_correction(&actual, &desired).is_empty());
        assert!(plan_order_correction(&[], &desired).is_empty());
    }

    fn resolved_urls(content: &str) -> Vec<String> {
        let mut resolved = Vec::new();
        let mut resolve = |url: &str, _caption: &str| {
            resolved.push(url.to_string());
            url.to_string()
        };
        parse_markdown_to_blocks(content, Some(&mut resolve));
        resolved
    }

    fn scanned_urls(content: &str) -> Vec<String> {
        parse_with_image_references(content)
            .1
            .into_iter()
            .map(|(url, _)| url)
            .collect()
    }

    #[test]
    fn scan_covers_every_url_the_parser_resolves() {
        let content = concat!(
            "# Heading ![head](h.png)\n",
            "- bullet ![list](b.png)\n",
            "- [ ] todo ![todo](t.png)\n",
            "1. ordered ![ord](o.png)\n",
            "> quote ![q](q.png)\n",
            "plain paragraph ![para](p.png)\n",
        );

        let mut resolved = resolved_urls(content);
        resolved.sort();
        assert_eq!(
            resolved,
            ["b.png", "h.png", "o.png", "p.png", "q.png", "t.png"],
            "parser-side expectations changed; update this repro"
        );

        let mut scanned = scanned_urls(content);
        scanned.sort();
        assert_eq!(
            scanned, resolved,
            "pre-scan and parser disagree: these images are never uploaded"
        );
    }

    #[test]
    fn scan_matches_parser_front_matter_gating() {
        let content = "---\nplain text ![x](x.png)\n---\n![kept](y.png)\n";

        let mut resolved = resolved_urls(content);
        resolved.sort();
        assert_eq!(resolved, ["x.png", "y.png"]);

        let mut scanned = scanned_urls(content);
        scanned.sort();
        assert_eq!(
            scanned, resolved,
            "pre-scan and parser disagree on non-YAML front matter"
        );
    }
}
