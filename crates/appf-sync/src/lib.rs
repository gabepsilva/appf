pub mod csv_import;
pub mod export;
pub mod import_retry;
pub mod importer;
pub mod pdf;
pub mod progress;
pub mod server_import;

use std::io::Write as _;
use std::path::{Path, PathBuf};

use appf_core::ctx::{resolve_in_tree, view_names, FOLDER_DEPTH};
use appf_core::losses::Losses;
use appf_core::output::{layout_name, print_json, str_field, term_safe_line};
use appf_core::{Ctx, Error, Result};
use serde_json::{json, Value};

use crate::csv_import::{import_csv, print_csv_import, CsvImport};
use crate::export::{
    allowed_on_windows, count_pages, expand_tilde, export_views_to_directory_with_losses,
    fetch_page_rendered, planned_path_inside_base, prepare_destination_directory, unique_path,
    FileLosses, DEFAULT_PAGE_BACKOFF_SECS, DEFAULT_PAGE_RETRIES,
};
use crate::importer::{ImportSummary, MarkdownImporter};
use crate::progress::Progress;
use crate::server_import::{
    import_document, import_zip, pick_kind, print_document_import, print_zip_import,
    DocumentImport, ImportKind, ZipImport, ZipSource,
};

const EXPORT_LIMITS_HELP: &str = "\
Markdown cannot hold everything AppFlowy can. An export followed by an import does not bring back:
  - the kind of toggles, callouts and columns: their text stays, as plain blocks;
  - the kind of videos, files, link previews, photo galleries, sub-pages and embedded databases:
    they become links or images;
  - mentions of a sub-page or a database row (they become text), and the name shown on a mention
    of a web address; other mentions, dates, reminders and inline formulas come back;
  - colours, fonts, text sizes, alignment, right-to-left direction, and comments on text;
  - the size, alignment and link of an image, and the captions of other blocks;
  - a table without a header row: its first row becomes the header;
  - a table's header column, column widths, and bold rows and columns;
  - blocks indented under a paragraph or heading, blocks inside a quote or callout, and blocks
    other than text, to-dos and list items inside a table cell: their text stays, in another place.
Databases of every kind and chats are skipped. Do not delete pages in AppFlowy because you have
an export of them, unless you can do without these. The export reports what it could not hold.";

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    #[command(
        about = "Export pages as Markdown: a leaf page to one file, a space or a page with children to a folder",
        after_help = EXPORT_LIMITS_HELP
    )]
    Export {
        #[arg(
            help = "Space or page to export (`Space/Page` or a view id); leave out for the whole workspace"
        )]
        path: Option<String>,
        #[arg(
            short = 'o',
            long = "output",
            help = "Where to write: a file or a folder for a leaf page (a name ending in / is a folder, made when missing), a new or empty directory for a tree"
        )]
        output: String,
        #[arg(
            long,
            value_enum,
            default_value_t = ExportFormat::Markdown,
            help = "Markdown files, or one PDF of a page or a database view, as Share > Export as of the web app makes it"
        )]
        format: ExportFormat,
        #[command(flatten)]
        pdf: pdf::PdfOptions,
    },
    #[command(
        about = "Import local Markdown, a CSV file as a grid, an HTML, Word or PDF file as a page, or a Notion or Confluence export, under a space or page",
        after_help = "A CSV, Notion or Confluence import that the server gives up because the workspace changed while it worked is tried again, at most 3 tries in all, with a note on stderr. When a new page appeared under PATH since the first try, appf does not try again: the error lists that page and gives the command to run once you have looked at it."
    )]
    Import {
        #[arg(
            help = "Space or page to import under (`Space/Page` or a view id); not the workspace root"
        )]
        path: String,
        #[arg(
            help = "Local Markdown or .txt file or directory, or a .csv, .html, .htm, .doc, .docx, .pdf or .zip file"
        )]
        local: String,
        #[arg(
            long,
            help = "Do not upload local images; their links are kept as written"
        )]
        no_assets: bool,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "Name of the page or grid when importing a single file (default: the file name)"
        )]
        title: Option<String>,
        #[arg(long, value_enum, help = "What made the .zip file")]
        from: Option<ZipSource>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ExportFormat {
    Markdown,
    Pdf,
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Export {
            path,
            output,
            format: ExportFormat::Pdf,
            pdf,
        } => pdf::export_pdf(ctx, path.as_deref(), &output, &pdf).await,
        Cmd::Export {
            path, output, pdf, ..
        } => {
            pdf.refuse_for_markdown()?;
            let ws = ctx.workspace_id().await?;
            let summary = cmd_export(ctx, &ws, path.as_deref(), &output).await?;
            print_export(ctx, &summary)
        }
        Cmd::Import {
            path,
            local,
            no_assets,
            title,
            from,
        } => {
            let ws = ctx.workspace_id().await?;
            match pick_kind(&expand_tilde(&local), from)? {
                ImportKind::Csv => {
                    let done = cmd_import_csv(ctx, &ws, &path, &local, no_assets, title.as_deref())
                        .await?;
                    print_csv_import(ctx, &done);
                    Ok(())
                }
                ImportKind::Document(_) => {
                    let done =
                        cmd_import_document(ctx, &ws, &path, &local, no_assets, title.as_deref())
                            .await?;
                    print_document_import(ctx, &done);
                    Ok(())
                }
                ImportKind::Zip(source) => {
                    let done = cmd_import_zip(
                        ctx,
                        &ws,
                        &path,
                        &local,
                        source,
                        no_assets,
                        title.as_deref(),
                    )
                    .await?;
                    print_zip_import(ctx, &done);
                    Ok(())
                }
                ImportKind::Markdown => {
                    let summary =
                        cmd_import(ctx, &ws, &path, &local, no_assets, title.as_deref()).await?;
                    print_import(ctx, &summary)
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportSummary {
    pub path: PathBuf,
    pub tree: bool,
    pub written: Vec<String>,
    pub skipped: Vec<String>,
    pub failed: Vec<String>,
    pub failed_pages: usize,
    pub unchanged: usize,
    pub warnings: Vec<String>,
    pub losses: Vec<FileLosses>,
}

impl ExportSummary {
    fn total_losses(&self) -> Losses {
        let mut total = Losses::default();
        for file in &self.losses {
            total.add(&file.losses);
        }
        total
    }

    pub fn loss_note(&self) -> Option<String> {
        if self.losses.is_empty() {
            return None;
        }
        let total = self.total_losses();
        let place = if self.tree {
            let written = self.written.len();
            let noun = if written == 1 { "page" } else { "pages" };
            format!(" (in {} of {written} {noun} written)", self.losses.len())
        } else {
            String::new()
        };
        let mut note = format!(
            "note: Markdown cannot hold everything, so an import of this export will not bring \
             back: {total}{place}. Keep the originals in AppFlowy if you need them as they are."
        );
        if self.unchanged > 0 {
            note.push_str(&format!(
                " Unchanged pages are not counted ({}).",
                self.unchanged
            ));
        }
        Some(note)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "path": self.path.display().to_string(),
            "kind": if self.tree { "tree" } else { "page" },
            "written": self.written.len(),
            "skipped": self.skipped.len(),
            "failed": self.failed_pages,
            "unchanged": self.unchanged,
            "written_files": self.written,
            "skipped_views": self.skipped,
            "failures": self.failed,
            "warnings": self.warnings,
            "losses": {
                "total": self.total_losses(),
                "files": self
                    .losses
                    .iter()
                    .map(|file| json!({"path": file.file, "counts": file.losses}))
                    .collect::<Vec<_>>(),
            },
        })
    }
}

pub async fn cmd_export(
    ctx: &Ctx,
    workspace_id: &str,
    path: Option<&str>,
    output: &str,
) -> Result<ExportSummary> {
    let is_root = path.unwrap_or("").trim_matches('/').is_empty();
    let workspace_tree = ctx.folder(workspace_id, FOLDER_DEPTH).await?;
    let names = view_names(&workspace_tree);
    let node = resolve_in_tree(&workspace_tree, path)?;
    let has_children = node
        .get("children")
        .and_then(Value::as_array)
        .is_some_and(|c| !c.is_empty());
    let is_tree = is_root || layout_name(&node) == "space" || has_children;

    if is_tree {
        let directory = prepare_destination_directory(output, workspace_id)?;
        let roots: &[Value] = if is_root {
            node.get("children")
                .and_then(Value::as_array)
                .map_or(&[], Vec::as_slice)
        } else {
            std::slice::from_ref(&node)
        };
        let progress = if ctx.json {
            Progress::inactive()
        } else {
            Progress::on_terminal()
        };
        let mut written = Vec::new();
        let mut warnings = Vec::new();
        let mut losses = Vec::new();
        let mut unchanged = 0usize;
        export_views_to_directory_with_losses(
            &ctx.client,
            workspace_id,
            roots,
            &directory,
            &names,
            &mut written,
            &mut warnings,
            &mut losses,
            Some(&mut unchanged),
            &progress,
        )
        .await?;
        let (skipped, failed, warnings) = split_warnings(warnings);
        let failed_pages = count_pages(roots).saturating_sub(written.len() + unchanged);
        return Ok(ExportSummary {
            path: directory,
            tree: true,
            written,
            skipped,
            failed,
            failed_pages,
            unchanged,
            warnings,
            losses,
        });
    }

    let view_id = match str_field(&node, "view_id", "") {
        "" => {
            return Err(Error::Other(
                "The view has no view id in the folder tree.".into(),
            ))
        }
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
    let page = fetch_page_rendered(
        &ctx.client,
        workspace_id,
        &view_id,
        Some(&name),
        &names,
        DEFAULT_PAGE_RETRIES,
        DEFAULT_PAGE_BACKOFF_SECS,
    )
    .await?;
    let file = leaf_file_path(output_path, &name)?;
    if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let file = unique_path(&file);
    write_new_file(&file, page.markdown.as_bytes())?;
    Ok(ExportSummary {
        path: file.clone(),
        tree: false,
        written: vec![file.display().to_string()],
        skipped: Vec::new(),
        failed: Vec::new(),
        failed_pages: 0,
        unchanged: 0,
        warnings: Vec::new(),
        losses: FileLosses::of(&file, page.losses).into_iter().collect(),
    })
}

pub fn write_new_file(file: &Path, bytes: &[u8]) -> Result<()> {
    let mut created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
        .map_err(|e| {
            Error::Other(format!(
                "Failed to write {}: {e}. appf does not write over a file or through a link here.",
                file.display()
            ))
        })?;
    created.write_all(bytes)?;
    Ok(())
}

pub fn file_inside_directory(directory: &Path, file_name: &str) -> Result<PathBuf> {
    planned_path_inside_base(directory, directory, file_name).ok_or_else(|| {
        Error::Validation(
            "The page was not exported: its file name would leave the export directory.".into(),
        )
    })
}

pub fn leaf_file_path(path: PathBuf, name: &str) -> Result<PathBuf> {
    file_path_with_extension(path, name, &["md", "markdown"])
}

pub fn file_path_with_extension(
    mut path: PathBuf,
    name: &str,
    extensions: &[&str],
) -> Result<PathBuf> {
    let extension = extensions[0];
    let names_a_folder = path
        .as_os_str()
        .to_string_lossy()
        .ends_with(std::path::is_separator);
    let without_slash: PathBuf = path.components().collect();
    if names_a_folder && without_slash.exists() && !without_slash.is_dir() {
        return Err(Error::Validation(format!(
            "{} ends with a slash, so it names a folder, but {} is not a folder.",
            path.display(),
            without_slash.display()
        )));
    }
    if path.is_dir() || names_a_folder {
        let fallback = "page";
        let file_name = format!(
            "{}.{extension}",
            allowed_on_windows(&appf_core::render::sanitize_filename(name, fallback))
        );
        return file_inside_directory(&path, &file_name);
    }
    let has_extension = path.extension().is_some_and(|ext| {
        let ext = ext.to_string_lossy().to_lowercase();
        extensions.contains(&ext.as_str())
    });
    if !has_extension {
        if let Some(file_name) = path.file_name() {
            let mut file_name = file_name.to_os_string();
            file_name.push(format!(".{extension}"));
            path.set_file_name(file_name);
        } else {
            path.push(format!("page.{extension}"));
        }
    }
    Ok(path)
}

fn split_warnings(warnings: Vec<String>) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut skipped = Vec::new();
    let mut failed = Vec::new();
    let mut other = Vec::new();
    for warning in warnings {
        if warning.starts_with("skipped non-document view") {
            skipped.push(warning);
        } else if warning.starts_with("failed to export")
            || warning.starts_with("failed to write")
            || warning.starts_with("failed to create folder")
        {
            failed.push(warning);
        } else {
            other.push(warning);
        }
    }
    (skipped, failed, other)
}

fn print_export(ctx: &Ctx, summary: &ExportSummary) -> Result<()> {
    if ctx.json {
        print_json(&summary.to_json());
    } else {
        print_export_for_people(summary);
    }
    match summary.failed_pages {
        0 if summary.failed.is_empty() => Ok(()),
        0 => Err(Error::Other("The export is not complete.".into())),
        pages => Err(Error::Other(format!(
            "{pages} {} not exported. When the cause is gone, run the same command again: it \
             writes only what is missing or changed.",
            if pages == 1 { "page was" } else { "pages were" }
        ))),
    }
}

fn print_export_for_people(summary: &ExportSummary) {
    for line in summary
        .skipped
        .iter()
        .chain(&summary.failed)
        .chain(&summary.warnings)
    {
        eprintln!("warning: {}", term_safe_line(line));
    }
    if let Some(note) = summary.loss_note() {
        eprintln!("{note}");
    }
    let destination = summary.path.display().to_string();
    let destination = term_safe_line(&destination);
    if !summary.tree {
        println!("Wrote {destination}");
        return;
    }
    let mut line = format!(
        "Wrote {} pages to {} ({} skipped, {} failed",
        summary.written.len(),
        destination,
        summary.skipped.len(),
        summary.failed_pages
    );
    if summary.unchanged > 0 {
        line.push_str(&format!(", {} unchanged", summary.unchanged));
    }
    line.push(')');
    println!("{line}");
}

fn refuse_the_workspace_root(path: &str) -> Result<()> {
    if path.trim_matches('/').is_empty() {
        return Err(Error::Validation(
            "Import needs a space or page as PATH; importing straight under the workspace \
             root would create spaces. Run `appf ls` and pick a space."
                .into(),
        ));
    }
    Ok(())
}

pub async fn cmd_import_csv(
    ctx: &Ctx,
    workspace_id: &str,
    path: &str,
    local: &str,
    no_assets: bool,
    title: Option<&str>,
) -> Result<CsvImport> {
    refuse_the_workspace_root(path)?;
    if no_assets {
        return Err(Error::Validation(
            "--no-assets is for Markdown; a CSV file has no images. Nothing was imported.".into(),
        ));
    }
    let parent_view_id = ctx.resolve_view_id(workspace_id, path).await?;
    import_csv(
        ctx,
        workspace_id,
        &parent_view_id,
        &expand_tilde(local),
        title,
    )
    .await
}

pub async fn cmd_import_document(
    ctx: &Ctx,
    workspace_id: &str,
    path: &str,
    local: &str,
    no_assets: bool,
    title: Option<&str>,
) -> Result<DocumentImport> {
    refuse_the_workspace_root(path)?;
    let local = expand_tilde(local);
    let ImportKind::Document(format) = pick_kind(&local, None)? else {
        return Err(Error::Validation(format!(
            "{} is not an HTML, Word or PDF file. Nothing was imported.",
            local.display()
        )));
    };
    if no_assets {
        return Err(Error::Validation(
            "--no-assets is for Markdown; the server takes the images of this file itself. \
             Nothing was imported."
                .into(),
        ));
    }
    let parent_view_id = ctx.resolve_view_id(workspace_id, path).await?;
    import_document(ctx, workspace_id, &parent_view_id, &local, format, title).await
}

pub async fn cmd_import_zip(
    ctx: &Ctx,
    workspace_id: &str,
    path: &str,
    local: &str,
    source: ZipSource,
    no_assets: bool,
    title: Option<&str>,
) -> Result<ZipImport> {
    refuse_the_workspace_root(path)?;
    if no_assets || title.is_some() {
        return Err(Error::Validation(
            "--no-assets and --title are not for a Notion or Confluence export: its pages keep \
             their own names and files. Nothing was imported."
                .into(),
        ));
    }
    let local = expand_tilde(local);
    let parent_view_id = ctx.resolve_view_id(workspace_id, path).await?;
    import_zip(ctx, workspace_id, &parent_view_id, &local, source).await
}

pub async fn cmd_import(
    ctx: &Ctx,
    workspace_id: &str,
    path: &str,
    local: &str,
    no_assets: bool,
    title: Option<&str>,
) -> Result<ImportSummary> {
    refuse_the_workspace_root(path)?;
    let local = expand_tilde(local);
    if title.is_some() && local.is_dir() {
        return Err(Error::Validation(
            "--title is for a single Markdown file; the page of a folder gets the folder's name. \
             Leave --title out, and change the name afterwards with `appf page rename`. Nothing \
             was imported."
                .into(),
        ));
    }
    let parent_view_id = ctx.resolve_view_id(workspace_id, path).await?;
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
            println!(
                "{}  {}",
                term_safe_line(&page.view_id),
                term_safe_line(&page.title)
            );
        }
        for warning in &summary.warnings {
            eprintln!("warning: {}", term_safe_line(warning));
        }
        for error in &summary.errors {
            eprintln!(
                "error: {}: {}",
                term_safe_line(&error.path),
                term_safe_line(&error.error)
            );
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
