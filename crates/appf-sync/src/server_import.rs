use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use appf_core::b64::base64_encode;
use appf_core::client::path_segment;
use appf_core::local_file::read_untrusted_file;
use appf_core::md5::md5;
use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

use crate::csv_import::{GIVE_UP_AFTER, POLL_EVERY};
use crate::import_retry::{import_command, wait_after_failed_try, FailedTry, IMPORT_TRIES};

const REPORT_GRACE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ZipSource {
    #[value(help = "A Notion export: Markdown & CSV, in a .zip file")]
    Notion,
    #[value(help = "A Confluence space export: HTML or CSV, in a .zip file")]
    Confluence,
}

impl ZipSource {
    pub fn wire(self) -> &'static str {
        match self {
            ZipSource::Notion => "notion",
            ZipSource::Confluence => "confluence",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ZipSource::Notion => "Notion",
            ZipSource::Confluence => "Confluence",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentFormat {
    Html,
    Doc,
    Docx,
    Pdf,
}

impl DocumentFormat {
    pub fn wire(self) -> &'static str {
        match self {
            DocumentFormat::Html => "html",
            DocumentFormat::Doc => "doc",
            DocumentFormat::Docx => "docx",
            DocumentFormat::Pdf => "pdf",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            DocumentFormat::Html => "text/html",
            DocumentFormat::Doc => "application/msword",
            DocumentFormat::Docx => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            DocumentFormat::Pdf => "application/pdf",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    Markdown,
    Csv,
    Document(DocumentFormat),
    Zip(ZipSource),
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

pub fn pick_kind(local: &Path, from: Option<ZipSource>) -> Result<ImportKind> {
    let ext = if local.is_file() {
        extension(local)
    } else {
        String::new()
    };
    match (ext.as_str(), from) {
        ("zip", Some(source)) => Ok(ImportKind::Zip(source)),
        ("zip", None) => Err(Error::Validation(format!(
            "{} is a .zip file: say what made it with --from notion or --from confluence. \
             Nothing was imported.",
            local.display()
        ))),
        (_, Some(_)) => Err(Error::Validation(format!(
            "--from is for a .zip export from Notion or Confluence; {} is not a .zip file. \
             Nothing was imported.",
            local.display()
        ))),
        ("csv", None) => Ok(ImportKind::Csv),
        ("html" | "htm", None) => Ok(ImportKind::Document(DocumentFormat::Html)),
        ("doc", None) => Ok(ImportKind::Document(DocumentFormat::Doc)),
        ("docx", None) => Ok(ImportKind::Document(DocumentFormat::Docx)),
        ("pdf", None) => Ok(ImportKind::Document(DocumentFormat::Pdf)),
        _ => Ok(ImportKind::Markdown),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DocumentImport {
    pub task_id: String,
    pub view_id: String,
    pub name: String,
    pub format: DocumentFormat,
    pub warnings: Vec<String>,
}

pub fn document_request(
    content: &[u8],
    file_name: &str,
    format: DocumentFormat,
    parent_view_id: &str,
    title: Option<&str>,
) -> Value {
    let mut request = json!({
        "content_length": content.len(),
        "md5_base64": base64_encode(&md5(content)),
        "file_name": file_name,
        "format": format.wire(),
        "parent_view_id": parent_view_id,
    });
    if let Some(title) = title {
        request["name"] = json!(title);
    }
    request
}

pub fn page_name(path: &Path, title: Option<&str>) -> String {
    match title {
        Some(title) => title.to_string(),
        None => path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

pub fn diagnostics_warnings(status: &Value) -> Vec<String> {
    let mut warnings: Vec<String> = status
        .pointer("/diagnostics/warnings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|warning| {
            let message = str_field(warning, "message", "");
            let message = if message.is_empty() {
                str_field(warning, "code", "")
            } else {
                message
            };
            match warning.get("count").and_then(Value::as_u64) {
                Some(count) if count > 1 => format!("{message} ({count} times)"),
                _ => message.to_string(),
            }
        })
        .collect();
    if let Some(more) = status
        .pointer("/diagnostics/omitted_warning_count")
        .and_then(Value::as_u64)
        .filter(|more| *more > 0)
    {
        warnings.push(format!(
            "{more} more warnings were not listed by the server"
        ));
    }
    warnings
}

pub enum DocumentProgress {
    Waiting,
    Done {
        view_id: String,
        warnings: Vec<String>,
    },
}

pub fn read_document_status(status: &Value) -> Result<DocumentProgress> {
    match str_field(status, "status", "") {
        "Completed" => match str_field(status, "view_id", "") {
            "" => Err(Error::Other(
                "The server says the import is done, but gives no view id.".into(),
            )),
            view_id => Ok(DocumentProgress::Done {
                view_id: view_id.to_string(),
                warnings: diagnostics_warnings(status),
            }),
        },
        "Pending" | "Processing" | "" => Ok(DocumentProgress::Waiting),
        other => {
            let why = match str_field(status, "error", "") {
                "" => other.to_lowercase(),
                error => error.to_string(),
            };
            Err(Error::Other(format!(
                "The server did not import the file: {why}"
            )))
        }
    }
}

pub async fn import_document(
    ctx: &Ctx,
    workspace_id: &str,
    parent_view_id: &str,
    local: &Path,
    format: DocumentFormat,
    title: Option<&str>,
) -> Result<DocumentImport> {
    let content = read_local(local)?;
    let file_name = local
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let base = format!("/api/import/{}/document", path_segment(workspace_id)?);
    let task = ctx
        .send(
            Method::POST,
            &base,
            Some(document_request(
                &content,
                &file_name,
                format,
                parent_view_id,
                title,
            )),
        )
        .await?;
    let (task_id, upload_url) = task_and_upload(&task)?;
    let status_path = format!("{base}/{}", path_segment(&task_id)?);
    let outcome = async {
        ctx.put_presigned(&upload_url, &content, format.content_type())
            .await?;
        wait_for(|| async {
            let status = ctx.get(&status_path, &[]).await?;
            Ok(match read_document_status(&status)? {
                DocumentProgress::Waiting => None,
                DocumentProgress::Done { view_id, warnings } => Some((view_id, warnings)),
            })
        })
        .await
    }
    .await;
    let (view_id, warnings) = cancel_on_error(ctx, &task_id, outcome).await?;
    Ok(DocumentImport {
        task_id,
        view_id,
        name: page_name(local, title),
        format,
        warnings,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct ZipImport {
    pub task_id: String,
    pub source: ZipSource,
    pub pages: Vec<(String, String)>,
    pub report: Value,
}

pub fn zip_request(content: &[u8]) -> Value {
    json!({
        "content_length": content.len(),
        "md5_base64": base64_encode(&md5(content)),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct UploadPart {
    pub number: u64,
    pub url: String,
    pub start: usize,
    pub end: usize,
}

pub fn multipart_plan(multipart: &Value, total: usize) -> Result<Vec<UploadPart>> {
    let urls = multipart
        .get("part_presigned_urls")
        .and_then(Value::as_array)
        .filter(|urls| !urls.is_empty())
        .ok_or_else(|| {
            Error::Other("The server asked for an upload in parts but gave no parts.".into())
        })?;
    let size = total.div_ceil(urls.len());
    let mut parts = Vec::with_capacity(urls.len());
    for part in urls {
        let number = part
            .get("part_number")
            .and_then(Value::as_u64)
            .filter(|number| *number >= 1)
            .ok_or_else(|| Error::Other("The server gave an upload part with no number.".into()))?;
        let start = (number as usize - 1).saturating_mul(size).min(total);
        parts.push(UploadPart {
            number,
            url: str_field(part, "presigned_url", "").to_string(),
            start,
            end: start.saturating_add(size).min(total),
        });
    }
    Ok(parts)
}

pub enum ZipProgress {
    Waiting,
    Done(Value),
    FailedAfterImporting,
}

pub const ZIP_FAILED_AFTER_IMPORTING: &str =
    "it failed after it had imported the items (the server's import report, sent by email when \
     the server can send mail, says why)";

fn imported_items(task: &Value) -> u64 {
    task.pointer("/import_report/imported_collabs")
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

pub fn read_zip_status(tasks: &Value, task_id: &str, source: ZipSource) -> Result<ZipProgress> {
    let task = tasks
        .get("tasks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|task| str_field(task, "task_id", "") == task_id);
    let Some(task) = task else {
        return Ok(ZipProgress::Waiting);
    };
    let failed = |what: &str| {
        Err(Error::Other(format!(
            "The server did not import the {} export: {what}. The server's import report, \
             sent by email when the server can send mail, says why.",
            source.label()
        )))
    };
    match task.get("status").and_then(Value::as_u64) {
        Some(1) => Ok(ZipProgress::Done(
            task.get("import_report").cloned().unwrap_or(Value::Null),
        )),
        Some(2) if imported_items(task) > 0 => Ok(ZipProgress::FailedAfterImporting),
        Some(2) => failed("it failed"),
        Some(3) => failed("the task expired"),
        Some(4) => failed("the task was cancelled"),
        _ => Ok(ZipProgress::Waiting),
    }
}

pub(crate) async fn child_ids(
    ctx: &Ctx,
    workspace_id: &str,
    parent_view_id: &str,
) -> Result<Vec<Value>> {
    let folder = ctx
        .get(
            &format!("/api/workspace/{}/folder", path_segment(workspace_id)?),
            &[
                ("depth", "1".to_string()),
                ("root_view_id", parent_view_id.to_string()),
            ],
        )
        .await?;
    Ok(folder
        .get("children")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

pub fn new_children(before: &[Value], after: &[Value]) -> Vec<(String, String)> {
    let known: HashSet<&str> = before
        .iter()
        .map(|child| str_field(child, "view_id", ""))
        .collect();
    after
        .iter()
        .filter(|child| !known.contains(str_field(child, "view_id", "")))
        .map(|child| {
            (
                str_field(child, "view_id", "").to_string(),
                str_field(child, "name", "").to_string(),
            )
        })
        .collect()
}

pub async fn import_zip(
    ctx: &Ctx,
    workspace_id: &str,
    parent_view_id: &str,
    local: &Path,
    source: ZipSource,
) -> Result<ZipImport> {
    let content = read_local(local)?;
    let from = ["--from", source.wire()];
    let before = child_ids(ctx, workspace_id, parent_view_id).await?;
    let mut this_try_began = before.clone();
    let mut try_number = 1;
    loop {
        let made = import_zip_once(ctx, workspace_id, parent_view_id, &content, source).await?;
        let after = child_ids(ctx, workspace_id, parent_view_id).await?;
        if let Some((task_id, report)) = made {
            let pages = new_children(&this_try_began, &after);
            let report = wait_for_report(ctx, &task_id, source, report, !pages.is_empty()).await;
            return Ok(ZipImport {
                task_id,
                source,
                pages,
                report,
            });
        }
        let what = format!("the {} export", source.label());
        let failed = FailedTry {
            what: &what,
            why: ZIP_FAILED_AFTER_IMPORTING,
            try_number,
        };
        let command = import_command(workspace_id, parent_view_id, local, &from);
        let pages = new_children(&before, &after);
        if !pages.is_empty() {
            return Err(failed.may_have_left(parent_view_id, &pages, &command));
        }
        if try_number >= IMPORT_TRIES {
            return Err(failed.out_of_tries(&command));
        }
        eprintln!("{}", failed.trying_again_note());
        tokio::time::sleep(wait_after_failed_try(try_number)).await;
        this_try_began = child_ids(ctx, workspace_id, parent_view_id).await?;
        let pages = new_children(&before, &this_try_began);
        if !pages.is_empty() {
            return Err(failed.may_have_left(parent_view_id, &pages, &command));
        }
        try_number += 1;
    }
}

async fn import_zip_once(
    ctx: &Ctx,
    workspace_id: &str,
    parent_view_id: &str,
    content: &[u8],
    source: ZipSource,
) -> Result<Option<(String, Value)>> {
    let path = format!(
        "/api/import/{}/{}",
        path_segment(workspace_id)?,
        source.wire()
    );
    let task = ctx
        .client
        .request(
            Method::POST,
            &path,
            Some(&[("page_id", parent_view_id.to_string())]),
            Some(zip_request(content)),
        )
        .await?;
    let task_id = str_field(&task, "task_id", "").to_string();
    if task_id.is_empty() {
        return Err(Error::Other(
            "The server did not start the import: it gave no task.".into(),
        ));
    }
    let outcome = async {
        upload_zip(ctx, &task, content).await?;
        wait_for(|| async {
            let tasks = ctx.get("/api/import", &[]).await?;
            Ok(match read_zip_status(&tasks, &task_id, source)? {
                ZipProgress::Waiting => None,
                ZipProgress::Done(report) => Some(Some(report)),
                ZipProgress::FailedAfterImporting => Some(None),
            })
        })
        .await
    }
    .await;
    let report = cancel_on_error(ctx, &task_id, outcome).await?;
    Ok(report.map(|report| (task_id, report)))
}

async fn wait_for_report(
    ctx: &Ctx,
    task_id: &str,
    source: ZipSource,
    mut report: Value,
    made_pages: bool,
) -> Value {
    let completed = Instant::now();
    while !report_is_ready(&report, made_pages) && completed.elapsed() < REPORT_GRACE {
        tokio::time::sleep(POLL_EVERY).await;
        let later = ctx
            .get("/api/import", &[])
            .await
            .and_then(|tasks| read_zip_status(&tasks, task_id, source));
        match later {
            Ok(ZipProgress::Done(later)) => report = later,
            Ok(ZipProgress::Waiting) => {}
            Ok(ZipProgress::FailedAfterImporting) | Err(_) => break,
        }
    }
    report
}

pub fn report_is_ready(report: &Value, made_pages: bool) -> bool {
    match report.get("total_collabs").and_then(Value::as_u64) {
        None => false,
        Some(0) => !made_pages,
        Some(_) => true,
    }
}

async fn upload_zip(ctx: &Ctx, task: &Value, content: &[u8]) -> Result<()> {
    const ZIP: &str = "application/zip";
    match task
        .get("multipart")
        .filter(|multipart| !multipart.is_null())
    {
        None => {
            let (_, url) = task_and_upload(task)?;
            ctx.put_presigned(&url, content, ZIP).await
        }
        Some(multipart) => {
            let mut done = Vec::new();
            for part in multipart_plan(multipart, content.len())? {
                let tag = ctx
                    .put_presigned_part(&part.url, &content[part.start..part.end], ZIP)
                    .await?;
                done.push(json!({"e_tag": tag, "part_number": part.number}));
            }
            ctx.send(
                Method::POST,
                "/api/import/complete-multipart",
                Some(json!({
                    "s3_key": str_field(multipart, "s3_key", ""),
                    "upload_id": str_field(multipart, "upload_id", ""),
                    "parts": done,
                })),
            )
            .await
            .map(|_| ())
        }
    }
}

fn read_local(local: &Path) -> Result<Vec<u8>> {
    read_untrusted_file(local, None).map_err(|refused| {
        Error::Validation(format!("{} was not imported: {refused}.", local.display()))
    })
}

fn task_and_upload(task: &Value) -> Result<(String, String)> {
    let task_id = str_field(task, "task_id", "");
    let upload_url = str_field(task, "presigned_url", "");
    if task_id.is_empty() || upload_url.is_empty() {
        return Err(Error::Other(
            "The server did not start the import: it gave no task or upload address.".into(),
        ));
    }
    Ok((task_id.to_string(), upload_url.to_string()))
}

async fn wait_for<T, F, Fut>(mut check: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Option<T>>>,
{
    let started = Instant::now();
    loop {
        if let Some(done) = check().await? {
            return Ok(done);
        }
        if started.elapsed() >= GIVE_UP_AFTER {
            return Err(Error::Other(format!(
                "The server did not finish the import within {} minutes; appf stopped it.",
                GIVE_UP_AFTER.as_secs() / 60
            )));
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
}

async fn cancel_on_error<T>(ctx: &Ctx, task_id: &str, outcome: Result<T>) -> Result<T> {
    if outcome.is_err() {
        if let Ok(task) = path_segment(task_id) {
            let _ = ctx
                .send(
                    Method::POST,
                    &format!("/api/import/tasks/{task}/cancel"),
                    None,
                )
                .await;
        }
    }
    outcome
}

impl DocumentImport {
    pub fn to_json(&self) -> Value {
        json!({
            "task_id": self.task_id,
            "view_id": self.view_id,
            "name": self.name,
            "format": self.format.wire(),
            "warnings": self.warnings,
        })
    }
}

impl ZipImport {
    pub fn to_json(&self) -> Value {
        json!({
            "task_id": self.task_id,
            "source": self.source.wire(),
            "pages": self.pages.iter().map(|(view_id, name)| json!({"view_id": view_id, "name": name})).collect::<Vec<_>>(),
            "report": self.report,
        })
    }
}

pub fn print_document_import(ctx: &Ctx, done: &DocumentImport) {
    if ctx.json {
        print_json(&done.to_json());
        return;
    }
    println!(
        "{}  {}",
        term_safe_line(&done.view_id),
        term_safe_line(&done.name)
    );
    for warning in &done.warnings {
        eprintln!("warning: {}", term_safe_line(warning));
    }
    println!("1 page imported, {} warnings", done.warnings.len());
}

pub fn print_zip_import(ctx: &Ctx, done: &ZipImport) {
    if ctx.json {
        print_json(&done.to_json());
        return;
    }
    for (view_id, name) in &done.pages {
        println!("{}  {}", term_safe_line(view_id), term_safe_line(name));
    }
    if !report_is_ready(&done.report, !done.pages.is_empty()) {
        println!(
            "{} export imported: {} {}; the server's report gave no count of the items",
            done.source.label(),
            done.pages.len(),
            if done.pages.len() == 1 {
                "page"
            } else {
                "pages"
            }
        );
        return;
    }
    let count = |key: &str| done.report.get(key).and_then(Value::as_u64).unwrap_or(0);
    println!(
        "{} export imported: {} of {} items, {} failed, {} skipped",
        done.source.label(),
        count("imported_collabs"),
        count("total_collabs"),
        count("failed_collabs"),
        count("skipped_collabs")
    );
}
