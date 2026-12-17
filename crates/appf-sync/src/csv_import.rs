use std::path::Path;
use std::time::{Duration, Instant};

use appf_core::client::path_segment;
use appf_core::local_file::read_untrusted_file;
use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

pub const POLL_EVERY: Duration = Duration::from_secs(1);
pub const GIVE_UP_AFTER: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq)]
pub struct CsvImport {
    pub task_id: String,
    pub page_view_id: String,
    pub view_id: String,
    pub database_id: String,
    pub name: String,
    pub rows: u64,
}

impl CsvImport {
    pub fn to_json(&self) -> Value {
        json!({
            "task_id": self.task_id,
            "page_view_id": self.page_view_id,
            "view_id": self.view_id,
            "database_id": self.database_id,
            "name": self.name,
            "rows": self.rows,
        })
    }
}

pub fn is_csv(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
}

pub fn database_name(path: &Path, title: Option<&str>) -> String {
    match title {
        Some(title) => title.to_string(),
        None => path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

pub fn create_request(content_length: usize, parent_view_id: &str, name: &str) -> Value {
    json!({
        "content_length": content_length,
        "mode": "create",
        "parent_view_id": parent_view_id,
        "name": name,
        "layout": "grid",
        "csv": {
            "has_header": true,
            "delimiter": ",",
            "quote": "\"",
            "escape": "\\",
            "encoding": "utf-8",
            "trim": false,
        },
    })
}

pub enum Progress {
    Waiting,
    Done(CsvImport),
}

pub fn read_status(status: &Value, name: &str) -> Result<Progress> {
    let rows = status
        .pointer("/progress/rows_processed")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    match str_field(status, "status", "") {
        "Completed" => {
            let view_id = str_field(status, "view_id", "");
            if view_id.is_empty() {
                return Err(Error::Other(
                    "The server says the CSV import is done, but gives no view id.".into(),
                ));
            }
            Ok(Progress::Done(CsvImport {
                task_id: str_field(status, "task_id", "").to_string(),
                page_view_id: view_id.to_string(),
                view_id: view_id.to_string(),
                database_id: str_field(status, "database_id", "").to_string(),
                name: name.to_string(),
                rows,
            }))
        }
        "Pending" | "Processing" | "Running" | "" => Ok(Progress::Waiting),
        other => {
            let why = match str_field(status, "error", "") {
                "" => other.to_lowercase(),
                error => error.to_string(),
            };
            Err(Error::Other(format!(
                "The server did not import the CSV file: {why}"
            )))
        }
    }
}

pub async fn import_csv(
    ctx: &Ctx,
    workspace_id: &str,
    parent_view_id: &str,
    local: &Path,
    title: Option<&str>,
) -> Result<CsvImport> {
    let content = read_untrusted_file(local, None).map_err(|refused| {
        Error::Validation(format!("{} was not imported: {refused}.", local.display()))
    })?;
    let name = database_name(local, title);
    let base = format!(
        "/api/workspace/{}/database/import/csv",
        path_segment(workspace_id)?
    );
    let task = ctx
        .send(
            Method::POST,
            &base,
            Some(create_request(content.len(), parent_view_id, &name)),
        )
        .await?;
    let task_id = str_field(&task, "task_id", "").to_string();
    let upload_url = str_field(&task, "presigned_url", "");
    if task_id.is_empty() || upload_url.is_empty() {
        return Err(Error::Other(
            "The server did not start a CSV import: it gave no task or upload address.".into(),
        ));
    }
    let status_path = format!("{base}/{}", path_segment(&task_id)?);
    let outcome = upload_and_wait(ctx, upload_url, &content, &status_path, &name).await;
    let mut done = match outcome {
        Ok(done) => done,
        Err(error) => {
            let _ = ctx
                .send(Method::POST, &format!("{status_path}/cancel"), None)
                .await;
            return Err(error);
        }
    };
    if let Some(page) = sidebar_page(ctx, workspace_id, &done.view_id).await {
        done.page_view_id = page;
    }
    Ok(done)
}

async fn sidebar_page(ctx: &Ctx, workspace_id: &str, view_id: &str) -> Option<String> {
    let path = format!(
        "/api/workspace/{}/page-view/{}",
        path_segment(workspace_id).ok()?,
        path_segment(view_id).ok()?
    );
    let page = ctx.get(&path, &[]).await.ok()?;
    let view = page.get("view").unwrap_or(&page);
    match str_field(view, "parent_view_id", "") {
        "" => None,
        parent => Some(parent.to_string()),
    }
}

async fn upload_and_wait(
    ctx: &Ctx,
    upload_url: &str,
    content: &[u8],
    status_path: &str,
    name: &str,
) -> Result<CsvImport> {
    ctx.put_presigned(upload_url, content, "text/csv").await?;
    let started = Instant::now();
    loop {
        let status = ctx.get(status_path, &[]).await?;
        if let Progress::Done(done) = read_status(&status, name)? {
            return Ok(done);
        }
        if started.elapsed() >= GIVE_UP_AFTER {
            return Err(Error::Other(format!(
                "The server did not finish the CSV import within {} minutes; appf stopped it.",
                GIVE_UP_AFTER.as_secs() / 60
            )));
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
}

pub fn print_csv_import(ctx: &Ctx, done: &CsvImport) {
    if ctx.json {
        print_json(&done.to_json());
        return;
    }
    println!(
        "{}  {}",
        term_safe_line(&done.page_view_id),
        term_safe_line(&done.name)
    );
    println!(
        "1 database imported, {} {}",
        done.rows,
        if done.rows == 1 { "row" } else { "rows" }
    );
}
