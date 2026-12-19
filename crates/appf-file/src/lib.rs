use std::path::{Path, PathBuf};

use appf_core::client::{path_segment, Download, MULTIPART_CHUNK_SIZE_BYTES};
use appf_core::config::temporary_sibling;
use appf_core::local_file::read_regular_file;
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    #[command(about = "Upload, download and manage stored files")]
    File {
        #[command(subcommand)]
        cmd: FileCmd,
    },
}

const FILE_ID_HELP: &str = "The file id may be given without the dot at its end and what follows \
it: `abc=` finds `abc=.` when the page holds one such file. `appf file ls` shows the full ids. A file id that starts with \
`-` is given as it is. Before the file id, write -o and -w with a space: `-o out.pdf`.";

const OPTION_IN_PLACE_OF_FILE_ID: &str = "This is an option joined to its value, standing where \
the file id belongs. Put it after the file id, or write it with a space: -o out.pdf, -w NAME.";

fn file_id_argument(given: &str) -> std::result::Result<String, String> {
    if is_an_option_joined_to_its_value(given) {
        return Err(OPTION_IN_PLACE_OF_FILE_ID.into());
    }
    Ok(given.to_string())
}

fn no_second_file_id(_: &str) -> std::result::Result<String, String> {
    Err("These commands take one file id.".into())
}

fn is_an_option_joined_to_its_value(given: &str) -> bool {
    let before_the_ending = given.split_once('.').map_or(given, |(before, _)| before);
    (given.starts_with("-o") || given.starts_with("-w")) && !before_the_ending.ends_with('=')
}

#[derive(Debug, clap::Subcommand)]
pub enum FileCmd {
    #[command(about = "Upload a local file; it is stored under the page's view id")]
    Upload {
        #[arg(help = "Local file to upload")]
        local_file: PathBuf,
        #[arg(long, help = "Page the file belongs to (PATH or view id)")]
        to: String,
        #[arg(long, help = "MIME type (guessed from the file name when left out)")]
        content_type: Option<String>,
    },
    #[command(about = "List the stored files of a page, with their full file ids")]
    Ls {
        #[arg(help = "Page the files belong to (PATH or view id)")]
        path: String,
    },
    #[command(
        about = "Print the URL of a stored file",
        after_help = FILE_ID_HELP
    )]
    Url {
        #[arg(help = "Page the file belongs to (PATH or view id)")]
        path: String,
        #[arg(
            allow_hyphen_values = true,
            value_parser = file_id_argument,
            help = "File id, as printed by `file upload` or `file ls`"
        )]
        file_id: String,
        #[arg(hide = true, value_name = "SECOND_FILE_ID", value_parser = no_second_file_id)]
        second_file_id: Option<String>,
    },
    #[command(
        about = "Download a stored file to disk",
        after_help = FILE_ID_HELP
    )]
    Download {
        #[arg(help = "Page the file belongs to (PATH or view id), or one full file URL")]
        path: String,
        #[arg(
            allow_hyphen_values = true,
            value_parser = file_id_argument,
            help = "File id (leave out when the first argument is a full file URL)"
        )]
        file_id: Option<String>,
        #[arg(hide = true, value_name = "SECOND_FILE_ID", value_parser = no_second_file_id)]
        second_file_id: Option<String>,
        #[arg(short, long, help = "Local file to write")]
        output: PathBuf,
        #[arg(long, help = "Overwrite the local file when it exists")]
        force: bool,
    },
    #[command(
        about = "Show size, type and last change time of a stored file",
        after_help = FILE_ID_HELP
    )]
    Info {
        #[arg(help = "Page the file belongs to (PATH or view id)")]
        path: String,
        #[arg(allow_hyphen_values = true, value_parser = file_id_argument, help = "File id")]
        file_id: String,
        #[arg(hide = true, value_name = "SECOND_FILE_ID", value_parser = no_second_file_id)]
        second_file_id: Option<String>,
    },
    #[command(
        about = "Delete a stored file for good",
        after_help = FILE_ID_HELP
    )]
    Rm {
        #[arg(help = "Page the file belongs to (PATH or view id)")]
        path: String,
        #[arg(allow_hyphen_values = true, value_parser = file_id_argument, help = "File id")]
        file_id: String,
        #[arg(hide = true, value_name = "SECOND_FILE_ID", value_parser = no_second_file_id)]
        second_file_id: Option<String>,
        #[arg(long, help = "Confirm the deletion")]
        yes: bool,
    },
    #[command(about = "Show the storage used by the workspace")]
    Usage,
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    let Cmd::File { cmd } = cmd;
    match cmd {
        FileCmd::Upload {
            local_file,
            to,
            content_type,
        } => upload(ctx, &local_file, &to, content_type.as_deref()).await,
        FileCmd::Ls { path } => ls(ctx, &path).await,
        FileCmd::Url { path, file_id, .. } => url(ctx, &path, &file_id).await,
        FileCmd::Download {
            path,
            file_id,
            output,
            force,
            ..
        } => download(ctx, &path, file_id.as_deref(), &output, force).await,
        FileCmd::Info { path, file_id, .. } => info(ctx, &path, &file_id).await,
        FileCmd::Rm {
            path, file_id, yes, ..
        } => rm(ctx, &path, &file_id, yes).await,
        FileCmd::Usage => usage(ctx).await,
    }
}

fn stored_file_path(ws: &str, kind: &str, parent: &str, file_id: &str) -> Result<String> {
    Ok(format!(
        "/api/file_storage/{}/v1/{kind}/{}/{}",
        path_segment(ws)?,
        path_segment(parent)?,
        path_segment(file_id)?
    ))
}

fn blob_path(ws: &str, parent: &str, file_id: &str) -> Result<String> {
    stored_file_path(ws, "blob", parent, file_id)
}

fn meta_path(ws: &str, parent: &str, file_id: &str) -> Result<String> {
    stored_file_path(ws, "metadata", parent, file_id)
}

pub fn parse_file_url(url: &str) -> Option<(String, String, String)> {
    let no_query = url.split(['?', '#']).next()?;
    let (_, rest) = no_query.split_once("/api/file_storage/")?;
    let (ws, rest) = rest.split_once("/v1/blob/")?;
    let (parent, file_id) = rest.split_once('/')?;
    let decode = |s: &str| {
        percent_decode_str(s)
            .decode_utf8()
            .ok()
            .map(|c| c.into_owned())
    };
    let (ws, parent, file_id) = (
        decode(ws)?,
        decode(parent)?,
        decode(file_id.trim_end_matches('/'))?,
    );
    if ws.is_empty() || parent.is_empty() || file_id.is_empty() {
        return None;
    }
    Some((ws, parent, file_id))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFile {
    pub file_id: String,
    pub file_type: String,
    pub file_size: Option<u64>,
    pub modified_at: String,
}

async fn files_of_page(ctx: &Ctx, ws: &str, parent: &str) -> Result<Vec<StoredFile>> {
    let listed = ctx
        .get(
            &format!("/api/file_storage/{}/blobs", path_segment(ws)?),
            &[],
        )
        .await?;
    let Some(entries) = listed.as_array() else {
        return Err(Error::Other(
            "The server sent no list of stored files.".into(),
        ));
    };
    let of_this_page = format!("{parent}_");
    let files = entries.iter().filter_map(|entry| {
        let file_id = str_field(entry, "file_id", "").strip_prefix(&of_this_page)?;
        (!file_id.is_empty()).then(|| StoredFile {
            file_id: file_id.to_string(),
            file_type: str_field(entry, "file_type", "?").to_string(),
            file_size: entry.get("file_size").and_then(Value::as_u64),
            modified_at: str_field(entry, "modified_at", "?").to_string(),
        })
    });
    Ok(files.collect())
}

pub fn match_file_id<'a>(files: &'a [StoredFile], given: &str) -> Result<Option<&'a str>> {
    if let Some(exact) = files.iter().find(|file| file.file_id == given) {
        return Ok(Some(&exact.file_id));
    }
    let without_ending = format!("{given}.");
    let found: Vec<&str> = files
        .iter()
        .map(|file| file.file_id.as_str())
        .filter(|file_id| file_id.starts_with(&without_ending))
        .collect();
    match found.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        several => {
            Err(Error::Validation(format!(
            "{} stored files of this page match '{given}': {}. Run the command again with one of \
             these full file ids.",
            several.len(),
            several.iter().map(|file_id| term_safe_line(file_id)).collect::<Vec<_>>().join(", ")
        )))
        }
    }
}

fn is_server_refusal(err: &Error) -> bool {
    matches!(err, Error::Api { .. } | Error::NonJsonBody { .. })
}

async fn longer_file_id(ctx: &Ctx, ws: &str, parent: &str, given: &str) -> Result<Option<String>> {
    let Ok(files) = files_of_page(ctx, ws, parent).await else {
        return Ok(None);
    };
    let found = match_file_id(&files, given)?;
    Ok(found.filter(|full| *full != given).map(str::to_string))
}

pub async fn ls(ctx: &Ctx, path: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let parent = ctx.resolve_view_id(&ws, path).await?;
    let files = files_of_page(ctx, &ws, &parent).await?;
    if ctx.json {
        let files: Vec<Value> = files
            .iter()
            .map(|file| {
                json!({
                    "parent_dir": parent,
                    "file_id": file.file_id,
                    "file_type": file.file_type,
                    "file_size": file.file_size,
                    "modified_at": file.modified_at,
                })
            })
            .collect();
        print_json(&Value::Array(files));
        return Ok(());
    }
    if files.is_empty() {
        println!("No stored files belong to this page.");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = files
        .iter()
        .map(|file| {
            vec![
                file.file_id.clone(),
                file.file_type.clone(),
                file.file_size
                    .map_or_else(|| "?".to_string(), |size| size.to_string()),
                file.modified_at.clone(),
            ]
        })
        .collect();
    print_table(&["FILE ID", "TYPE", "BYTES", "MODIFIED"], &rows);
    Ok(())
}

pub fn pick_content_type(given: Option<&str>, file: &Path) -> String {
    given
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .or_else(|| mime_guess::from_path(file).first_raw().map(str::to_string))
        .unwrap_or_else(|| "application/octet-stream".to_string())
}

async fn read_local_file(local_file: &Path) -> std::result::Result<Vec<u8>, String> {
    let path = local_file.to_path_buf();
    match tokio::task::spawn_blocking(move || read_regular_file(&path)).await {
        Ok(read) => read.map_err(|refused| refused.to_string()),
        Err(join_error) => Err(join_error.to_string()),
    }
}

pub async fn upload(
    ctx: &Ctx,
    local_file: &Path,
    to: &str,
    content_type: Option<&str>,
) -> Result<()> {
    let content = read_local_file(local_file).await.map_err(|err| {
        Error::Validation(format!(
            "Cannot read the local file '{}': {err}. Check the path.",
            local_file.display()
        ))
    })?;
    let ws = ctx.workspace_id().await?;
    let parent = ctx.resolve_view_id(&ws, to).await?;
    let content_type = pick_content_type(content_type, local_file);
    let data = if content.len() >= MULTIPART_CHUNK_SIZE_BYTES {
        ctx.client
            .upload_file_multipart(&ws, &parent, &content, &content_type)
            .await?
    } else {
        ctx.client
            .upload_file_blob_v1(&ws, &parent, &content, &content_type)
            .await?
    };
    if matches!(str_field(&data, "file_id", ""), "." | "..") {
        return Err(Error::Other(
            "The upload answer has a file id that cannot go into a URL; appf does not use it."
                .into(),
        ));
    }
    if ctx.json {
        print_json(&data);
    } else {
        println!(
            "file id: {}",
            term_safe_line(str_field(&data, "file_id", ""))
        );
        println!("url: {}", term_safe_line(str_field(&data, "url", "")));
    }
    Ok(())
}

pub async fn url(ctx: &Ctx, path: &str, file_id: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let parent = ctx.resolve_view_id(&ws, path).await?;
    let longer = longer_file_id(ctx, &ws, &parent, file_id).await?;
    let file_id = longer.as_deref().unwrap_or(file_id);
    let url = ctx.client.file_blob_url_v1(&ws, &parent, file_id).await;
    if ctx.json {
        print_json(&json!({"url": url, "parent_dir": parent, "file_id": file_id}));
    } else {
        println!("{url}");
    }
    Ok(())
}

pub async fn download(
    ctx: &Ctx,
    path: &str,
    file_id: Option<&str>,
    output: &Path,
    force: bool,
) -> Result<()> {
    let named_by_page = file_id.is_some();
    let (ws, parent, mut file_id) = match file_id {
        Some(file_id) => {
            let ws = ctx.workspace_id().await?;
            let parent = ctx.resolve_view_id(&ws, path).await?;
            (ws, parent, file_id.to_string())
        }
        None => parse_file_url(path).ok_or_else(|| {
            Error::Validation(
                "Give PATH and FILE_ID, or one full file URL (…/api/file_storage/<ws>/v1/blob/<dir>/<file id>).".into(),
            )
        })?,
    };
    if !force && output.exists() {
        return Err(Error::Other(format!(
            "'{}' already exists. Choose another name or pass --force.",
            output.display()
        )));
    }
    let saved = match save_file(ctx, &ws, &parent, &file_id, output).await {
        Err(err) if named_by_page && is_server_refusal(&err) => {
            let Some(longer) = longer_file_id(ctx, &ws, &parent, &file_id).await? else {
                return Err(err);
            };
            file_id = longer;
            save_file(ctx, &ws, &parent, &file_id, output).await?
        }
        other => other?,
    };
    if ctx.json {
        print_json(&json!({
            "file": output.display().to_string(),
            "file_id": file_id,
            "bytes": saved.bytes,
            "content_type": saved.content_type,
        }));
    } else {
        println!("saved {} bytes to {}", saved.bytes, output.display());
    }
    Ok(())
}

async fn save_file(
    ctx: &Ctx,
    ws: &str,
    parent: &str,
    file_id: &str,
    output: &Path,
) -> Result<Download> {
    let source = blob_path(ws, parent, file_id)?;
    let partial = temporary_sibling(output);
    match save_stream(ctx, &source, &partial, output).await {
        Ok(saved) => Ok(saved),
        Err(err) => {
            let _ = tokio::fs::remove_file(&partial).await;
            Err(match err {
                Error::Io(err) => {
                    Error::Other(format!("Cannot write '{}': {err}", output.display()))
                }
                other => other,
            })
        }
    }
}

async fn save_stream(ctx: &Ctx, source: &str, partial: &Path, output: &Path) -> Result<Download> {
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(partial)
        .await?;
    let saved = ctx.client.download_to(source, &mut file).await?;
    drop(file);
    tokio::fs::rename(partial, output).await?;
    Ok(saved)
}

pub async fn stored_type(ctx: &Ctx, ws: &str, parent: &str, file_id: &str) -> Option<String> {
    let path = meta_path(ws, parent, file_id).ok()?;
    let data = ctx.get(&path, &[]).await.ok()?;
    let kind = str_field(&data, "file_type", "");
    (!kind.is_empty()).then(|| kind.to_string())
}

pub async fn info(ctx: &Ctx, path: &str, file_id: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let parent = ctx.resolve_view_id(&ws, path).await?;
    let data = match ctx.get(&meta_path(&ws, &parent, file_id)?, &[]).await {
        Err(err) if is_server_refusal(&err) => {
            let Some(longer) = longer_file_id(ctx, &ws, &parent, file_id).await? else {
                return Err(err);
            };
            ctx.get(&meta_path(&ws, &parent, &longer)?, &[]).await?
        }
        other => other?,
    };
    if ctx.json {
        print_json(&data);
    } else {
        println!(
            "file id: {}",
            term_safe_line(str_field(&data, "file_id", file_id))
        );
        println!(
            "type: {}",
            term_safe_line(str_field(&data, "file_type", "?"))
        );
        match data.get("file_size").and_then(Value::as_u64) {
            Some(size) => println!("size: {size} bytes"),
            None => println!("size: ?"),
        }
        println!(
            "modified: {}",
            term_safe_line(str_field(&data, "modified_at", "?"))
        );
    }
    Ok(())
}

pub async fn rm(ctx: &Ctx, path: &str, file_id: &str, yes: bool) -> Result<()> {
    if !yes {
        return Err(Error::Validation(
            "This deletes the stored file for good. Run again with --yes to confirm.".into(),
        ));
    }
    let ws = ctx.workspace_id().await?;
    let parent = ctx.resolve_view_id(&ws, path).await?;
    let files = files_of_page(ctx, &ws, &parent).await.map_err(|e| {
        Error::Other(format!(
            "Nothing was deleted: the files of this page could not be listed, so '{file_id}' \
             could not be checked. {e}"
        ))
    })?;
    let Some(stored) = match_file_id(&files, file_id)?.map(str::to_string) else {
        return Err(Error::Validation(format!(
            "This page holds no stored file '{file_id}'. Nothing was deleted. \
             `appf file ls` shows the file ids."
        )));
    };
    ctx.send(Method::DELETE, &blob_path(&ws, &parent, &stored)?, None)
        .await?;
    if ctx.json {
        print_json(&json!({"deleted": true, "parent_dir": parent, "file_id": stored}));
    } else {
        println!("deleted {}", term_safe_line(&stored));
    }
    Ok(())
}

pub async fn usage(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let data = ctx
        .get(
            &format!("/api/file_storage/{}/usage", path_segment(&ws)?),
            &[],
        )
        .await?;
    if ctx.json {
        print_json(&data);
    } else {
        match data.get("consumed_capacity").and_then(Value::as_u64) {
            Some(bytes) => println!("used: {bytes} bytes"),
            None => println!("used: ?"),
        }
        println!(
            "accounting: {}",
            term_safe_line(str_field(&data, "accounting_state", "?"))
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls_with_encoded_ids() {
        let (ws, dir, id) =
            parse_file_url("https://h.example/api/file_storage/w1/v1/blob/d1/abc%3D.%2F?x=1")
                .unwrap();
        assert_eq!(
            (ws.as_str(), dir.as_str(), id.as_str()),
            ("w1", "d1", "abc=./")
        );
        assert!(parse_file_url("https://h.example/other").is_none());
    }

    #[test]
    fn guesses_content_type() {
        assert_eq!(pick_content_type(None, Path::new("a.txt")), "text/plain");
        assert_eq!(pick_content_type(Some("x/y"), Path::new("a.txt")), "x/y");
        assert_eq!(
            pick_content_type(None, Path::new("a.zzzq")),
            "application/octet-stream"
        );
    }

    #[test]
    fn paths_encode_equals() {
        assert!(blob_path("w", "d", "a=b.").unwrap().ends_with("/d/a%3Db."));
    }
}
