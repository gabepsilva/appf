//! Markdown export and import: `appf export` and `appf import`.
//!
//! The engines are copied from weironz/appflowy_mcp (Apache-2.0):
//! `export.rs` (from `src/tools/export.rs`) and `importer.rs` (from
//! `src/importer.rs`). The command code below is ported from that project's
//! `src/cli.rs` (`cmd_export`, `cmd_import`).

pub mod export;
pub mod importer;
pub mod progress;

use std::path::PathBuf;

use appf_core::output::{layout_name, print_json, str_field};
use appf_core::{Ctx, Error, Result};
use serde_json::{json, Value};

use crate::export::{
    expand_tilde, export_views_to_directory_stats, fetch_page_markdown,
    prepare_destination_directory, unique_path, DEFAULT_PAGE_BACKOFF_SECS, DEFAULT_PAGE_RETRIES,
};
use crate::importer::{ImportSummary, MarkdownImporter};
use crate::progress::Progress;

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    /// Export pages as Markdown: a leaf page to one file, a space or a page with children to a folder.
    Export {
        /// Space or page to export (`Space/Page` or a view id); leave out for the whole workspace.
        path: Option<String>,
        /// Where to write: a file for a leaf page, a new or empty directory for a tree.
        #[arg(short = 'o', long = "output")]
        output: String,
    },
    /// Import a local Markdown file or directory as pages under a space or page.
    Import {
        /// Space or page to import under (`Space/Page` or a view id); not the workspace root.
        path: String,
        /// Local Markdown file, or a directory of Markdown files.
        local: String,
        /// Do not upload local images; their links are kept as written.
        #[arg(long)]
        no_assets: bool,
        /// Title of the page when importing a single file (default: the file name).
        #[arg(long)]
        title: Option<String>,
    },
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Export { path, output } => {
            let ws = ctx.workspace_id().await?;
            let summary = cmd_export(ctx, &ws, path.as_deref(), &output).await?;
            print_export(ctx, &summary);
            Ok(())
        }
        Cmd::Import {
            path,
            local,
            no_assets,
            title,
        } => {
            let ws = ctx.workspace_id().await?;
            let summary = cmd_import(ctx, &ws, &path, &local, no_assets, title.as_deref()).await?;
            print_import(ctx, &summary)
        }
    }
}

/// What an export did. `written` holds the files written.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportSummary {
    /// The directory (tree export) or file (leaf export) written to.
    pub path: PathBuf,
    /// True for a tree export into a directory.
    pub tree: bool,
    pub written: Vec<String>,
    /// Views that are not documents (grid, board, calendar, chat), by name.
    pub skipped: Vec<String>,
    /// Pages that could not be fetched or written, with the reason.
    pub failed: Vec<String>,
    /// Pages left alone because an earlier export into the same directory
    /// already holds them unchanged.
    pub unchanged: usize,
    /// Other warnings (manifest problems and the like).
    pub warnings: Vec<String>,
}

impl ExportSummary {
    pub fn to_json(&self) -> Value {
        json!({
            "path": self.path.display().to_string(),
            "kind": if self.tree { "tree" } else { "page" },
            "written": self.written.len(),
            "skipped": self.skipped.len(),
            "failed": self.failed.len(),
            "unchanged": self.unchanged,
            "written_files": self.written,
            "skipped_views": self.skipped,
            "failures": self.failed,
            "warnings": self.warnings,
        })
    }
}

/// Export `path` (or the whole workspace) to `output`.
pub async fn cmd_export(
    ctx: &Ctx,
    workspace_id: &str,
    path: Option<&str>,
    output: &str,
) -> Result<ExportSummary> {
    let is_root = path.unwrap_or("").trim_matches('/').is_empty();
    let node = ctx.resolve_path(workspace_id, path).await?;
    let has_children = node
        .get("children")
        .and_then(Value::as_array)
        .is_some_and(|c| !c.is_empty());
    let is_tree = is_root || layout_name(&node) == "space" || has_children;

    if is_tree {
        // Checked before any page is fetched.
        let directory = prepare_destination_directory(output, workspace_id)?;
        let roots = if is_root {
            node.get("children")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        } else {
            vec![node.clone()]
        };
        let progress = if ctx.json {
            Progress::inactive()
        } else {
            Progress::on_terminal()
        };
        let mut written = Vec::new();
        let mut warnings = Vec::new();
        let mut unchanged = 0usize;
        export_views_to_directory_stats(
            &ctx.client,
            workspace_id,
            &roots,
            &directory,
            &mut written,
            &mut warnings,
            Some(&mut unchanged),
            &progress,
        )
        .await?;
        let (skipped, failed, warnings) = split_warnings(warnings);
        return Ok(ExportSummary {
            path: directory,
            tree: true,
            written,
            skipped,
            failed,
            unchanged,
            warnings,
        });
    }

    // Leaf page -> a single Markdown file.
    let view_id = match str_field(&node, "view_id", "") {
        "" => return Err(Error::Other("The view has no view id in the folder tree.".into())),
        id => id.to_string(),
    };
    let name = match str_field(&node, "name", "") {
        "" => view_id.clone(),
        name => name.to_string(),
    };
    let kind = layout_name(&node);
    if kind != "page" {
        return Err(Error::Validation(format!(
            "'{name}' is a {kind}, not a document; only documents export to Markdown."
        )));
    }
    let output_path = expand_tilde(output);
    if output_path.as_os_str().is_empty() {
        return Err(Error::Validation(
            "-o needs a file path (ending in .md) or a directory.".into(),
        ));
    }
    let markdown = fetch_page_markdown(
        &ctx.client,
        workspace_id,
        &view_id,
        Some(&name),
        DEFAULT_PAGE_RETRIES,
        DEFAULT_PAGE_BACKOFF_SECS,
    )
    .await?;
    let file = leaf_file_path(output_path, &name);
    if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let file = unique_path(&file);
    std::fs::write(&file, &markdown)?;
    Ok(ExportSummary {
        path: file.clone(),
        tree: false,
        written: vec![file.display().to_string()],
        skipped: Vec::new(),
        failed: Vec::new(),
        unchanged: 0,
        warnings: Vec::new(),
    })
}

/// Where a leaf page goes: into `<dir>/<name>.md` when `output` is a
/// directory, else `output` with `.md` added unless it ends in `.md` or
/// `.markdown`.
pub fn leaf_file_path(mut path: PathBuf, name: &str) -> PathBuf {
    if path.is_dir() {
        let fallback = "page";
        path.push(format!(
            "{}.md",
            appf_core::render::sanitize_filename(name, fallback)
        ));
        return path;
    }
    let is_markdown = path.extension().is_some_and(|ext| {
        let ext = ext.to_string_lossy().to_lowercase();
        ext == "md" || ext == "markdown"
    });
    if !is_markdown {
        if let Some(file_name) = path.file_name() {
            let mut file_name = file_name.to_os_string();
            file_name.push(".md");
            path.set_file_name(file_name);
        } else {
            path.push("page.md");
        }
    }
    path
}

/// Sort the engine's warnings into skipped views, failed pages and the rest.
fn split_warnings(warnings: Vec<String>) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut skipped = Vec::new();
    let mut failed = Vec::new();
    let mut other = Vec::new();
    for warning in warnings {
        if warning.starts_with("skipped non-document view") {
            skipped.push(warning);
        } else if warning.starts_with("failed to export") || warning.starts_with("failed to write")
            || warning.starts_with("failed to create folder")
        {
            failed.push(warning);
        } else {
            other.push(warning);
        }
    }
    (skipped, failed, other)
}

fn print_export(ctx: &Ctx, summary: &ExportSummary) {
    if ctx.json {
        print_json(&summary.to_json());
        return;
    }
    for line in summary.skipped.iter().chain(&summary.failed).chain(&summary.warnings) {
        eprintln!("warning: {line}");
    }
    if !summary.tree {
        println!("Wrote {}", summary.path.display());
        return;
    }
    let mut line = format!(
        "Wrote {} pages to {} ({} skipped, {} failed",
        summary.written.len(),
        summary.path.display(),
        summary.skipped.len(),
        summary.failed.len()
    );
    if summary.unchanged > 0 {
        line.push_str(&format!(", {} unchanged", summary.unchanged));
    }
    line.push(')');
    println!("{line}");
}

/// Import `local` (a Markdown file or directory) under `path`.
pub async fn cmd_import(
    ctx: &Ctx,
    workspace_id: &str,
    path: &str,
    local: &str,
    no_assets: bool,
    title: Option<&str>,
) -> Result<ImportSummary> {
    if path.trim_matches('/').is_empty() {
        return Err(Error::Validation(
            "Import needs a space or page as PATH; importing straight under the workspace \
             root would create spaces. Run `appf ls` and pick a space."
                .into(),
        ));
    }
    let parent_view_id = ctx.resolve_view_id(workspace_id, path).await?;
    let local = expand_tilde(local);
    if !local.exists() {
        return Err(Error::Validation(format!(
            "{} does not exist. Give a Markdown file or a directory.",
            local.display()
        )));
    }
    let mut importer = MarkdownImporter::new(ctx.client.clone(), workspace_id);
    if !ctx.json {
        importer.set_progress(Progress::on_terminal());
    }
    let local_str = local.to_string_lossy().into_owned();
    if local.is_dir() {
        importer
            .import_directory(&local_str, &parent_view_id, !no_assets)
            .await
    } else {
        importer
            .import_file(&local_str, &parent_view_id, title, !no_assets)
            .await
    }
}

fn print_import(ctx: &Ctx, summary: &ImportSummary) -> Result<()> {
    if ctx.json {
        print_json(&serde_json::to_value(summary)?);
    } else {
        for page in &summary.created_pages {
            println!("{}  {}", page.view_id, page.title);
        }
        for warning in &summary.warnings {
            eprintln!("warning: {warning}");
        }
        for error in &summary.errors {
            eprintln!("error: {}: {}", error.path, error.error);
        }
        println!(
            "{} pages imported, {} images uploaded, {} warnings, {} errors",
            summary.created_page_count,
            summary.uploaded_asset_count,
            summary.warning_count,
            summary.error_count
        );
    }
    if summary.created_page_count == 0 && summary.error_count > 0 {
        return Err(Error::Other(
            "No page was created; see the errors above.".into(),
        ));
    }
    Ok(())
}
