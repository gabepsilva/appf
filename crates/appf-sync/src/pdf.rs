use std::path::PathBuf;

use appf_core::client::path_segment;
use appf_core::ctx::{resolve_in_tree, FOLDER_DEPTH};
use appf_core::output::{database_layout, layout_name, print_json, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Value};

use crate::export::{expand_tilde, unique_path};
use crate::{file_path_with_extension, write_new_file};

const PDF_MAGIC: &[u8] = b"%PDF";

#[derive(Debug, Args)]
pub struct PdfOptions {
    #[arg(
        long,
        help = "PDF of a page: leave out the pages its text links to, as the switch Include linked pages does when it is off"
    )]
    no_linked_pages: bool,
    #[arg(
        long,
        value_enum,
        value_name = "SIZE",
        help = "PDF of a database view: the paper, A4 when left out. Wide tables go on to more pages"
    )]
    page_size: Option<PageSize>,
    #[arg(long, help = "PDF of a database view: lay the paper on its side")]
    landscape: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PageSize {
    A4,
    A3,
    Letter,
    Legal,
}

impl PageSize {
    fn stored(self) -> &'static str {
        match self {
            PageSize::A4 => "a4",
            PageSize::A3 => "a3",
            PageSize::Letter => "letter",
            PageSize::Legal => "legal",
        }
    }
}

impl PdfOptions {
    pub fn refuse_for_markdown(&self) -> Result<()> {
        if self.no_linked_pages || self.page_size.is_some() || self.landscape {
            return Err(Error::Validation(
                "--no-linked-pages, --page-size and --landscape go with --format pdf.".into(),
            ));
        }
        Ok(())
    }

    pub fn query(&self, kind: &str) -> Result<Vec<(&'static str, String)>> {
        let is_database = database_layout_of(kind);
        if is_database && self.no_linked_pages {
            return Err(Error::Validation(format!(
                "--no-linked-pages is for a page; this is a {kind}."
            )));
        }
        if !is_database && (self.page_size.is_some() || self.landscape) {
            return Err(Error::Validation(format!(
                "--page-size and --landscape are for a database view; this is a {kind}."
            )));
        }
        let linked_pages = !is_database && !self.no_linked_pages;
        let mut query = vec![
            ("include_nested", linked_pages.to_string()),
            ("include_database", "true".to_string()),
            ("include_images", "true".to_string()),
            ("max_depth", "2".to_string()),
        ];
        if let Some(size) = self.page_size {
            query.push(("page_size", size.stored().to_string()));
        }
        if self.landscape {
            query.push(("landscape", "true".to_string()));
        }
        Ok(query)
    }
}

pub fn view_shown_on_open(node: &Value) -> &Value {
    let is_container = node
        .get("extra")
        .and_then(|extra| extra.get("is_database_container"))
        .and_then(Value::as_bool)
        == Some(true);
    let first_tab = node
        .get("children")
        .and_then(Value::as_array)
        .and_then(|tabs| tabs.first());
    match first_tab {
        Some(tab) if is_container => tab,
        _ => node,
    }
}

fn database_layout_of(kind: &str) -> bool {
    (1..=11).any(|layout| database_layout(layout) == Some(kind))
}

pub async fn export_pdf(
    ctx: &Ctx,
    path: Option<&str>,
    output: &str,
    options: &PdfOptions,
) -> Result<()> {
    let path = path
        .filter(|path| !path.trim_matches('/').is_empty())
        .ok_or_else(|| {
            Error::Validation("A PDF is made of one page or view: give its path.".into())
        })?;
    let ws = ctx.workspace_id().await?;
    let tree = ctx.folder(&ws, FOLDER_DEPTH).await?;
    let node = resolve_in_tree(&tree, Some(path))?;
    let kind = layout_name(&node);
    if matches!(kind, "space" | "chat") {
        return Err(Error::Validation(format!(
            "A {kind} has no PDF; export a page or a database view."
        )));
    }
    let query = options.query(kind)?;
    let view_id = str_field(view_shown_on_open(&node), "view_id", "").to_string();
    let name = str_field(&node, "name", &view_id).to_string();
    let output_path = expand_tilde(output);
    if output_path.as_os_str().is_empty() {
        return Err(Error::Validation(
            "-o needs a file path (ending in .pdf) or a directory.".into(),
        ));
    }
    let answer = ctx
        .client
        .request_bytes_ext(
            Method::POST,
            &format!(
                "/api/export/view/{}/{}/pdf",
                path_segment(&ws)?,
                path_segment(&view_id)?
            ),
            Some(&query),
            None,
            &[],
        )
        .await?;
    if !answer.body.starts_with(PDF_MAGIC) {
        return Err(Error::Other(format!(
            "The server did not send a PDF (status {}, {}).",
            answer.status,
            answer.content_type.as_deref().unwrap_or("no content type")
        )));
    }
    let file = file_path_with_extension(output_path, &name, &["pdf"])?;
    if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let file: PathBuf = unique_path(&file);
    write_new_file(&file, &answer.body)?;
    if ctx.json {
        print_json(&json!({
            "path": file.display().to_string(),
            "view_id": view_id,
            "bytes": answer.body.len(),
        }));
    } else {
        println!("Wrote {}", term_safe_line(&file.display().to_string()));
    }
    Ok(())
}

pub fn pdf_query_of(options: &PdfOptions, kind: &str) -> Result<Value> {
    let query = options.query(kind)?;
    Ok(Value::Object(
        query
            .into_iter()
            .map(|(key, value)| (key.to_string(), Value::String(value)))
            .collect(),
    ))
}
