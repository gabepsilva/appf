//! Document commands: `doc get|blocks|append|video|image|rm-block` and `save`.

pub mod edit;
pub mod ops;
pub mod slash;

use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};

use appf_core::output::{print_json, print_table};
use appf_core::{Ctx, Error, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::Value;

use ops::Source;

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Read and edit the content of a document page.
    #[command(subcommand)]
    Doc(DocCmd),
    /// Make a new page from Markdown and print its view id.
    Save {
        /// Space/Page path or view id of the parent.
        parent_path: String,
        /// Name of the new page.
        title: String,
        #[command(flatten)]
        input: Input,
    },
}

#[derive(Debug, Subcommand)]
pub enum DocCmd {
    /// Print a document, as Markdown or as the server's JSON.
    Get {
        /// Space/Page path or document id.
        path: String,
        /// Output form.
        #[arg(long, value_enum, default_value_t = Format::Markdown)]
        format: Format,
    },
    /// List the top-level blocks: index, block id, type and a text preview.
    Blocks {
        /// Space/Page path or document id.
        path: String,
    },
    /// Add Markdown at the end of a document.
    Append {
        /// Space/Page path or document id.
        path: String,
        #[command(flatten)]
        input: Input,
    },
    /// Put a video block into a document, from a link or an uploaded file.
    Video {
        /// Space/Page path or document id.
        path: String,
        #[command(flatten)]
        media: Media,
        /// Name shown for the video. Default: the file name.
        #[arg(long)]
        name: Option<String>,
    },
    /// Put an image block into a document, from a link or an uploaded file.
    Image {
        /// Space/Page path or document id.
        path: String,
        #[command(flatten)]
        media: Media,
    },
    /// Remove blocks (and everything inside them) by id.
    RmBlock {
        /// Space/Page path or document id.
        path: String,
        /// Block ids, as `appf doc blocks` shows them.
        #[arg(required = true)]
        block_ids: Vec<String>,
    },
    /// Add one block of the kind a "/" menu item of the AppFlowy apps makes.
    Add(slash::AddArgs),
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Format {
    Markdown,
    Json,
}

/// Where Markdown comes from: --file, --content, else standard input.
#[derive(Debug, Args)]
pub struct Input {
    /// Read the Markdown from this file.
    #[arg(long, value_name = "F", conflicts_with = "content")]
    file: Option<PathBuf>,
    /// The Markdown itself.
    #[arg(long, value_name = "TEXT")]
    content: Option<String>,
}

impl Input {
    fn read(&self) -> Result<String> {
        if let Some(file) = &self.file {
            return std::fs::read_to_string(file)
                .map_err(|e| Error::Other(format!("Cannot read {}: {e}", file.display())));
        }
        if let Some(content) = &self.content {
            return Ok(content.clone());
        }
        if std::io::stdin().is_terminal() {
            return Err(Error::Validation(
                "No content. Give --content TEXT, --file F, or pipe Markdown in.".into(),
            ));
        }
        Ok(std::io::read_to_string(std::io::stdin())?)
    }
}

/// A media block source: a link or a local file.
#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("source").required(true).multiple(false).args(["url", "file"])))]
pub struct Media {
    /// Link to the file on the web.
    #[arg(long)]
    url: Option<String>,
    /// Local file to upload into the document's storage.
    #[arg(long, value_name = "LOCAL")]
    file: Option<PathBuf>,
    /// Top-level position, 0 is the top. Default: the end.
    #[arg(long, value_name = "N")]
    index: Option<u32>,
}

impl Media {
    fn source(&self) -> Result<Source<'_>> {
        match (&self.url, &self.file) {
            (Some(u), None) => Ok(Source::Url(u)),
            (None, Some(f)) => Ok(Source::File(Path::new(f))),
            _ => Err(Error::Validation("Give exactly one of --url and --file.".into())),
        }
    }
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Save {
            parent_path,
            title,
            input,
        } => {
            let out = ops::save(ctx, &parent_path, &title, &input.read()?).await?;
            if ctx.json {
                print_json(&out);
            } else {
                match out.get("page").and_then(|p| p.get("view_id")) {
                    Some(Value::String(id)) => println!("{id}"),
                    _ => print_json(&out),
                }
            }
            Ok(())
        }
        Cmd::Doc(cmd) => run_doc(ctx, cmd).await,
    }
}

async fn run_doc(ctx: &Ctx, cmd: DocCmd) -> Result<()> {
    match cmd {
        DocCmd::Get { path, format } => match format {
            Format::Json => print_json(&ops::get_json(ctx, &path).await?),
            Format::Markdown => {
                let out = ops::get_markdown(ctx, &path).await?;
                if ctx.json {
                    print_json(&out);
                } else {
                    print!("{}", out.get("markdown").and_then(Value::as_str).unwrap_or(""));
                }
            }
        },
        DocCmd::Blocks { path } => {
            let out = ops::blocks(ctx, &path).await?;
            if ctx.json {
                print_json(&out);
            } else {
                let rows: Vec<Vec<String>> = out
                    .get("blocks")
                    .and_then(Value::as_array)
                    .map(|a| a.as_slice())
                    .unwrap_or(&[])
                    .iter()
                    .map(|b| {
                        ["index", "id", "type", "preview"]
                            .iter()
                            .map(|k| match b.get(*k) {
                                Some(Value::String(s)) => s.clone(),
                                Some(v) => v.to_string(),
                                None => String::new(),
                            })
                            .collect()
                    })
                    .collect();
                if rows.is_empty() {
                    println!("(no blocks)");
                } else {
                    print_table(&["#", "BLOCK ID", "TYPE", "PREVIEW"], &rows);
                }
                if let Some(d) = out.get("dangling_ids").and_then(Value::as_array) {
                    if !d.is_empty() {
                        eprintln!("warning: {} child id(s) point at no block: {d:?}", d.len());
                    }
                }
            }
        }
        DocCmd::Append { path, input } => {
            let out = ops::append(ctx, &path, &input.read()?).await?;
            if ctx.json {
                print_json(&out);
            } else {
                println!(
                    "Added {} block(s) to {}",
                    out.get("block_count").unwrap_or(&Value::Null),
                    out.get("view_id").and_then(Value::as_str).unwrap_or("")
                );
            }
        }
        DocCmd::Video { path, media, name } => {
            let out = ops::insert_media(
                ctx,
                &path,
                "video",
                media.source()?,
                name.as_deref(),
                media.index,
            )
            .await?;
            print_media(ctx, &out);
        }
        DocCmd::Image { path, media } => {
            let out =
                ops::insert_media(ctx, &path, "image", media.source()?, None, media.index).await?;
            print_media(ctx, &out);
        }
        DocCmd::RmBlock { path, block_ids } => {
            let out = ops::remove(ctx, &path, &block_ids).await?;
            if ctx.json {
                print_json(&out);
            } else {
                let n = out.get("removed").and_then(Value::as_array).map_or(0, Vec::len);
                println!("Removed {n} block(s), counting the ones inside them.");
            }
        }
        DocCmd::Add(args) => slash::run(ctx, args).await?,
    }
    Ok(())
}

fn print_media(ctx: &Ctx, out: &Value) {
    if ctx.json {
        print_json(out);
        return;
    }
    let s = |k: &str| out.get(k).map(|v| v.as_str().map_or(v.to_string(), str::to_string)).unwrap_or_default();
    let url = out
        .get("data")
        .and_then(|d| d.get("url"))
        .and_then(Value::as_str)
        .unwrap_or("");
    println!("Added {} block {} at index {}: {url}", s("type"), s("block_id"), s("index"));
}
