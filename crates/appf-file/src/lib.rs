use std::path::{Path, PathBuf};

use appf_core::client::{path_segment, Download, MULTIPART_CHUNK_SIZE_BYTES};
use appf_core::config::temporary_sibling;
use appf_core::output::{print_json, str_field};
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
    #[command(about = "Print the URL of a stored file")]
    Url {
        #[arg(help = "Page the file belongs to (PATH or view id)")]
        path: String,
        #[arg(help = "File id, as printed by `file upload`")]
        file_id: String,
    },
    #[command(about = "Download a stored file to disk")]
    Download {
        #[arg(help = "Page the file belongs to (PATH or view id), or one full file URL")]
        path: String,
        #[arg(help = "File id (leave out when the first argument is a full file URL)")]
        file_id: Option<String>,
        #[arg(short, long, help = "Local file to write")]
        output: PathBuf,
        #[arg(long, help = "Overwrite the local file when it exists")]
        force: bool,
    },
    #[command(about = "Show size, type and last change time of a stored file")]
    Info {
        #[arg(help = "Page the file belongs to (PATH or view id)")]
        path: String,
        #[arg(help = "File id")]
        file_id: String,
    },
    #[command(about = "Delete a stored file for good")]
    Rm {
        #[arg(help = "Page the file belongs to (PATH or view id)")]
        path: String,
        #[arg(help = "File id")]
        file_id: String,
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
        FileCmd::Url { path, file_id } => url(ctx, &path, &file_id).await,
        FileCmd::Download {
            path,
            file_id,
            output,
            force,
        } => download(ctx, &path, file_id.as_deref(), &output, force).await,
        FileCmd::Info { path, file_id } => info(ctx, &path, &file_id).await,
        FileCmd::Rm { path, file_id, yes } => rm(ctx, &path, &file_id, yes).await,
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
    let decode = |s: &str| percent_decode_str(s).decode_utf8().ok().map(|c| c.into_owned());
    let (ws, parent, file_id) = (decode(ws)?, decode(parent)?, decode(file_id.trim_end_matches('/'))?);
    if ws.is_empty() || parent.is_empty() || file_id.is_empty() {
        return None;
    }
    Some((ws, parent, file_id))
}

pub fn pick_content_type(given: Option<&str>, file: &Path) -> String {
    given
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .or_else(|| mime_guess::from_path(file).first_raw().map(str::to_string))
        .unwrap_or_else(|| "application/octet-stream".to_string())
}

pub async fn upload(ctx: &Ctx, local_file: &Path, to: &str, content_type: Option<&str>) -> Result<()> {
    let content = tokio::fs::read(local_file).await.map_err(|err| {
        Error::Validation(format!(
            "Cannot read the local file '{}': {err}. Check the path.",
            local_file.display()
        ))
    })?;
    let ws = ctx.workspace_id().await?;
    let parent = ctx.resolve_view_id(&ws, to).await?;
    let content_type = pick_content_type(content_type, local_file);
    let data = if content.len() >= MULTIPART_CHUNK_SIZE_BYTES {
        ctx.client.upload_file_multipart(&ws, &parent, &content, &content_type).await?
    } else {
        ctx.client.upload_file_blob_v1(&ws, &parent, &content, &content_type).await?
    };
    if ctx.json {
        print_json(&data);
    } else {
        println!("file id: {}", str_field(&data, "file_id", ""));
        println!("url: {}", str_field(&data, "url", ""));
    }
    Ok(())
}

pub async fn url(ctx: &Ctx, path: &str, file_id: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let parent = ctx.resolve_view_id(&ws, path).await?;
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
    let (ws, parent, file_id) = match file_id {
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
    let source = blob_path(&ws, &parent, &file_id)?;
    let partial = temporary_sibling(output);
    let saved = match save_stream(ctx, &source, &partial, output).await {
        Ok(saved) => saved,
        Err(err) => {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(match err {
                Error::Io(err) => Error::Other(format!("Cannot write '{}': {err}", output.display())),
                other => other,
            });
        }
    };
    if ctx.json {
        print_json(&json!({
            "file": output.display().to_string(),
            "bytes": saved.bytes,
            "content_type": saved.content_type,
        }));
    } else {
        println!("saved {} bytes to {}", saved.bytes, output.display());
    }
    Ok(())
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

pub async fn info(ctx: &Ctx, path: &str, file_id: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let parent = ctx.resolve_view_id(&ws, path).await?;
    let data = ctx.get(&meta_path(&ws, &parent, file_id)?, &[]).await?;
    if ctx.json {
        print_json(&data);
    } else {
        println!("file id: {}", str_field(&data, "file_id", file_id));
        println!("type: {}", str_field(&data, "file_type", "?"));
        match data.get("file_size").and_then(Value::as_u64) {
            Some(size) => println!("size: {size} bytes"),
            None => println!("size: ?"),
        }
        println!("modified: {}", str_field(&data, "modified_at", "?"));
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
    ctx.send(Method::DELETE, &blob_path(&ws, &parent, file_id)?, None).await?;
    if ctx.json {
        print_json(&json!({"deleted": true, "parent_dir": parent, "file_id": file_id}));
    } else {
        println!("deleted {file_id}");
    }
    Ok(())
}

pub async fn usage(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let data = ctx
        .get(&format!("/api/file_storage/{}/usage", path_segment(&ws)?), &[])
        .await?;
    if ctx.json {
        print_json(&data);
    } else {
        match data.get("consumed_capacity").and_then(Value::as_u64) {
            Some(bytes) => println!("used: {bytes} bytes"),
            None => println!("used: ?"),
        }
        println!("accounting: {}", str_field(&data, "accounting_state", "?"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls_with_encoded_ids() {
        let (ws, dir, id) = parse_file_url(
            "https://h.example/api/file_storage/w1/v1/blob/d1/abc%3D.%2F?x=1",
        )
        .unwrap();
        assert_eq!((ws.as_str(), dir.as_str(), id.as_str()), ("w1", "d1", "abc=./"));
        assert!(parse_file_url("https://h.example/other").is_none());
    }

    #[test]
    fn guesses_content_type() {
        assert_eq!(pick_content_type(None, Path::new("a.txt")), "text/plain");
        assert_eq!(pick_content_type(Some("x/y"), Path::new("a.txt")), "x/y");
        assert_eq!(pick_content_type(None, Path::new("a.zzzq")), "application/octet-stream");
    }

    #[test]
    fn paths_encode_equals() {
        assert!(blob_path("w", "d", "a=b.").unwrap().ends_with("/d/a%3Db."));
    }
}
