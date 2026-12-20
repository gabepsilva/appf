pub mod actions;
pub mod blank;
pub mod callout_icon;
pub mod comment;
mod dashboard_copy;
mod database;
pub mod edit;
pub mod font;
pub mod layout;
pub mod modify;
pub mod note;
pub mod ops;
pub mod slash;

use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};

use appf_core::output::{print_json, term_safe, term_safe_line};
use appf_core::text_input::{read_text_file, read_text_from};
use appf_core::{Ctx, Error, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::Value;

use ops::Source;

#[derive(Debug, Subcommand)]
pub enum Cmd {
    #[command(subcommand, about = "Read and edit the content of a document page")]
    Doc(DocCmd),
    #[command(
        subcommand,
        about = "The quick notes of the pen button at the bottom of the web app's sidebar"
    )]
    Note(note::NoteCmd),
    #[command(
        about = "Make a new page from Markdown and print its view id",
        after_help = INLINE_ITEMS_HELP
    )]
    Save {
        #[arg(help = "Space/Page path or view id of the parent")]
        parent_path: String,
        #[arg(allow_hyphen_values = true, help = "Name of the new page")]
        title: String,
        #[command(flatten)]
        input: Input,
        #[arg(long, help = NOTIFY_HELP)]
        notify: bool,
    },
}

pub const INLINE_ITEMS_HELP: &str = "The marks of a line of text, as `appf doc get` prints them:
  **bold**  *italic*  <u>underline</u>  ~~strikethrough~~  `code`  [a link](https://example.com)
__bold__ and _italic_ work too. The colour and the font of text have no mark: see `appf doc text-color` and `appf doc font`.

Inside a line of text, as `appf doc get` prints them:
  @[Plan](Space/Plan)                   a mention of a page, by path or id; ID#BLOCK for a block of it
  @[Plan](subpage:Space/Plan)           a sub-page mention, as Create sub-page of the web app's @ menu
  @[Example](https://example.com)       a mention of a web address
  @[Ada](person:ada@example.com)        a mention of a member, by email, name or id
  @[24 Dec](date:2026-12-24)            a date; date:2026-12-24T09:00 shows the time too
  @[Call](date:2026-12-24T09:00?reminder=oneHourBefore)
                                        a date with a reminder: atTimeOfEvent, fiveMinsBefore,
                                        tenMinsBefore, fifteenMinsBefore, thirtyMinsBefore,
                                        oneHourBefore, twoHoursBefore, onDayOfEvent, oneDayBefore,
                                        twoDaysBefore, oneWeekBefore, or none
  $E=mc^2$                              a formula
The text in [ ] is only a label: the app shows the page's name, the date or the member's name.
Write \\@ or \\$ for the sign itself.";

pub const BLOCK_RUNS_HELP: &str =
    "With --json, a block that has text also has `text`: its pieces in order, each with
`insert` (the characters) and `attributes` (the marks as they are stored: bold, italic,
underline, strikethrough, code, href, font_color, bg_color, font_family and so on). A piece with a text
colour or a text background that `appf doc text-color` or `appf doc text-background` can
write also has `text_color` or `text_background`: the colour as those commands take it.";

pub const NOTIFY_HELP: &str = "Send a notification to the members the text mentions, as the switch \"Send notification\" of the web app's @ menu. Without it they only see the mention";

#[derive(Debug, Subcommand)]
pub enum DocCmd {
    #[command(about = "Print a document, as Markdown or as the server's JSON")]
    Get {
        #[arg(help = PATH_HELP)]
        path: String,
        #[arg(long, value_enum, default_value_t = Format::Markdown, help = "Output form")]
        format: Format,
    },
    #[command(
        about = "List the top-level blocks: index, block id, type and a text preview",
        after_help = BLOCK_RUNS_HELP
    )]
    Blocks {
        #[arg(help = PATH_HELP)]
        path: String,
        #[arg(
            long,
            help = "List every block, also the ones inside other blocks, with the block each one is inside"
        )]
        all: bool,
    },
    #[command(
        about = "Add Markdown at the end of a document",
        after_help = INLINE_ITEMS_HELP
    )]
    Append {
        #[arg(help = PATH_HELP)]
        path: String,
        #[command(flatten)]
        input: AppendInput,
        #[arg(
            long,
            help = "When the page holds nothing but blank lines, put the text in their place. A page with other content keeps its blank lines. Without it only the empty paragraph a new page starts with is replaced"
        )]
        replace_blank: bool,
        #[arg(long, help = NOTIFY_HELP)]
        notify: bool,
    },
    #[command(about = "Put a video block into a document, from a link or an uploaded file")]
    Video {
        #[arg(help = PATH_HELP)]
        path: String,
        #[command(flatten)]
        media: Media,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "Name shown for the video. Default: the file name"
        )]
        name: Option<String>,
    },
    #[command(
        about = "Put an image block into a document, from a link or an uploaded file",
        after_help = "Without --width the image fills the width of the text, as in the web app."
    )]
    Image {
        #[arg(help = PATH_HELP)]
        path: String,
        #[command(flatten)]
        media: Media,
        #[arg(
            long,
            value_name = "PIXELS",
            value_parser = slash::image_width,
            allow_negative_numbers = true,
            help = "Width of the image in the page, in pixels; decimals such as 347.65 are kept, as the web app keeps them. Default: the width of the text"
        )]
        width: Option<f64>,
    },
    #[command(about = "Remove blocks (and everything inside them) by id")]
    RmBlock {
        #[arg(help = PATH_HELP)]
        path: String,
        #[arg(
            required = true,
            allow_hyphen_values = true,
            help = "Block ids, as `appf doc blocks` shows them"
        )]
        block_ids: Vec<String>,
    },
    #[command(
        about = "Add one block of the kind a \"/\" menu item of the AppFlowy apps makes",
        after_help = INLINE_ITEMS_HELP
    )]
    Add(Box<slash::AddArgs>),
    #[command(
        about = "Change the text of one block; it keeps its kind, its data and the blocks inside it",
        after_help = INLINE_ITEMS_HELP
    )]
    SetText(modify::SetTextArgs),
    #[command(
        about = "Move one block, with the blocks inside it, to another place in the document",
        after_help = "The block and the blocks inside it keep their ids, so `appf doc link`, block mentions and comments still find them. The web app gives a dragged block new ids; appf does not.\n\nThe move is two changes: the first takes the block out, the second puts it back at its new place. If appf is stopped between them, the block is missing from the page until it is added back. If the server refuses the second change, appf says so and prints the missing blocks as JSON to add back by hand; their text stays in the page."
    )]
    MoveBlock(modify::MoveArgs),
    #[command(
        subcommand,
        visible_alias = "comments",
        about = "List, add, reply to, resolve and delete the comments on the text of a page"
    )]
    Comment(comment::CommentCmd),
    #[command(
        about = "Colour the text of one block, or the parts of it that match --match (web app: Text color)"
    )]
    TextColor(actions::TextColourArgs),
    #[command(
        about = "Give the text of one block, or the parts that match --match, a background colour (web app: Background color in the text toolbar)"
    )]
    TextBackground(actions::TextColourArgs),
    #[command(
        about = "Give one block a background colour (web app: block menu, Background color)"
    )]
    BlockBackground(actions::BlockColourArgs),
    #[command(
        about = "Give a callout its own text colour (web app: block menu of a callout, Text color)",
        after_help = "Without it, the text of a callout has the colour that goes with its background. To colour only some characters, use `appf doc text-color`."
    )]
    CalloutTextColor(actions::CalloutTextColourArgs),
    #[command(
        about = "Change or remove the icon of a callout: an emoji, or an icon of the web app's Icon tab (web app: click the icon)"
    )]
    CalloutIcon(callout_icon::CalloutIconArgs),
    #[command(
        about = "Set the font of the text of one block, or of the parts that match --match (Font in the text toolbar)"
    )]
    Font(font::FontArgs),
    #[command(
        about = "Set the width of an image that is on the page (web app: drag the edge of the image)",
        after_help = "The height follows the width. The block keeps its id, its file and its alignment."
    )]
    ImageWidth(actions::ImageWidthArgs),
    #[command(
        about = "Align one block of text, an image, a video or a PDF to the left, the centre or the right (web app: Align in the block's toolbar)"
    )]
    Align(actions::AlignArgs),
    #[command(
        about = "Copy one block, with the blocks inside it, right below it (web app: block menu, Duplicate)"
    )]
    Duplicate(actions::BlockArgs),
    #[command(
        about = "Turn one block of text into another kind, keeping its text (web app: block menu, Turn into)"
    )]
    TurnInto(actions::TurnIntoArgs),
    #[command(
        about = "Set the header row, the header column, the row and column colours and the column widths of a table (web app: the menus of a row and of a column, and the edge of a column)",
        after_help = layout::TABLE_HELP
    )]
    Table(layout::TableArgs),
    #[command(
        about = "Fold or unfold a toggle list or a toggle heading (web app: the arrow in front of it)"
    )]
    Toggle(layout::ToggleArgs),
    #[command(
        about = "Add columns to a columns block, and set how wide each of its columns is",
        after_help = layout::COLUMNS_HELP
    )]
    Columns(layout::ColumnsArgs),
    #[command(
        about = "Print the web app's link to one block of a page (web app: block menu, Copy link to block)"
    )]
    Link(actions::LinkArgs),
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Format {
    Markdown,
    Json,
}

#[derive(Debug, Args)]
pub struct Input {
    #[arg(
        long,
        value_name = "F",
        conflicts_with = "content",
        help = "Read the Markdown from this file"
    )]
    file: Option<PathBuf>,
    #[arg(
        long,
        value_name = "TEXT",
        allow_hyphen_values = true,
        help = "The Markdown itself"
    )]
    content: Option<String>,
    #[arg(long, help = SMART_SYMBOLS_HELP)]
    smart_symbols: bool,
}

pub const PATH_HELP: &str = "Space/Page path, document id, or row:<ROW_ID>";

pub const KEEP_EMPTY_START_HELP: &str =
    "Keep the empty paragraph a page starts with. Without it, when that paragraph is all the page holds, \
the new block takes its place. An empty line added later always stays";

pub const SMART_SYMBOLS_HELP: &str =
    "Turn -> into →, => into ⇒ and -- into —, as the web app does while you type. \
Code, formulas and web addresses stay as written";

impl Input {
    fn read(&self) -> Result<String> {
        markdown_from(
            self.file.as_deref(),
            self.content.as_deref(),
            "--content TEXT",
        )
    }
}

#[derive(Debug, Args)]
pub struct AppendInput {
    #[arg(
        allow_hyphen_values = true,
        conflicts_with = "file",
        value_parser = text_without_the_old_option,
        help = "The Markdown to add. Left out or `-`: read standard input"
    )]
    text: Option<String>,
    #[arg(long, value_name = "F", help = "Read the Markdown from this file")]
    file: Option<PathBuf>,
    #[arg(long, help = SMART_SYMBOLS_HELP)]
    smart_symbols: bool,
}

impl AppendInput {
    fn read(&self) -> Result<String> {
        let text = self.text.as_deref().filter(|text| *text != "-");
        markdown_from(self.file.as_deref(), text, "TEXT")
    }
}

fn text_without_the_old_option(text: &str) -> std::result::Result<String, String> {
    if text == "--content" || text.starts_with("--content=") {
        return Err("doc append has no --content: give the text itself, as in `appf doc append PATH 'A note'`".into());
    }
    Ok(text.to_string())
}

fn markdown_from(file: Option<&Path>, text: Option<&str>, text_form: &str) -> Result<String> {
    if let Some(file) = file {
        return read_text_file(file);
    }
    if let Some(text) = text {
        return Ok(text.to_string());
    }
    if std::io::stdin().is_terminal() {
        return Err(Error::Validation(format!(
            "No content. Give {text_form}, --file F, or pipe Markdown in."
        )));
    }
    read_text_from(std::io::stdin())
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("source").required(true).multiple(false).args(["url", "file"])))]
pub struct Media {
    #[arg(long, help = "Link to the file on the web")]
    url: Option<String>,
    #[arg(
        long,
        value_name = "LOCAL",
        help = "Local file to upload into the document's storage"
    )]
    file: Option<PathBuf>,
    #[arg(
        long,
        value_name = "N",
        help = "Top-level position, 0 is the top. Default: the end"
    )]
    index: Option<u32>,
    #[arg(long, help = KEEP_EMPTY_START_HELP)]
    keep_empty_start: bool,
}

impl Media {
    fn source(&self) -> Result<Source<'_>> {
        match (&self.url, &self.file) {
            (Some(u), None) => Ok(Source::Url(u)),
            (None, Some(f)) => Ok(Source::File(Path::new(f))),
            _ => Err(Error::Validation(
                "Give exactly one of --url and --file.".into(),
            )),
        }
    }
}

pub async fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Save {
            parent_path,
            title,
            input,
            notify,
        } => {
            let out = ops::save_with(
                ctx,
                &parent_path,
                &title,
                &input.read()?,
                input.smart_symbols,
                notify,
            )
            .await?;
            if ctx.json {
                print_json(&out);
            } else {
                match out.get("page").and_then(|p| p.get("view_id")) {
                    Some(Value::String(id)) => println!("{}", term_safe_line(id)),
                    _ => print_json(&out),
                }
            }
            Ok(())
        }
        Cmd::Doc(cmd) => run_doc(ctx, cmd).await,
        Cmd::Note(cmd) => note::run_note(ctx, cmd).await,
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
                    let markdown = out.get("markdown").and_then(Value::as_str).unwrap_or("");
                    if std::io::stdout().is_terminal() {
                        print!("{}", term_safe(markdown));
                    } else {
                        print!("{markdown}");
                    }
                }
            }
        },
        DocCmd::Blocks { path, all: true } => modify::run_blocks_all(ctx, &path).await?,
        DocCmd::Blocks { path, all: false } => {
            let out = ops::blocks(ctx, &path).await?;
            if ctx.json {
                print_json(&out);
            } else {
                modify::print_block_table(&out, &["#", "BLOCK ID", "TYPE", "PREVIEW"], |b| {
                    ["index", "id", "type", "preview"]
                        .iter()
                        .map(|k| match b.get(*k) {
                            Some(Value::String(s)) => s.clone(),
                            Some(v) => v.to_string(),
                            None => String::new(),
                        })
                        .collect()
                });
            }
        }
        DocCmd::Append {
            path,
            input,
            replace_blank,
            notify,
        } => {
            let options = ops::AppendOptions {
                smart_symbols: input.smart_symbols,
                notify,
                replace_blank,
            };
            let out = ops::append_with(ctx, &path, &input.read()?, options).await?;
            if ctx.json {
                print_json(&out);
            } else {
                let blank_lines = out.get("replaced_blank_lines").and_then(Value::as_array);
                let replaced = match blank_lines {
                    Some(lines) => {
                        format!(" (in place of the page's {} blank line(s))", lines.len())
                    }
                    None if out.get("replaced_empty_paragraph").is_some() => {
                        " (in place of the page's empty first paragraph)".to_string()
                    }
                    None => String::new(),
                };
                println!(
                    "Added {} block(s) to {}{replaced}",
                    out.get("block_count").unwrap_or(&Value::Null),
                    term_safe_line(&written_to(
                        &path,
                        out.get("view_id").and_then(Value::as_str).unwrap_or("")
                    )?)
                );
            }
            if let Some(note) = out.get("note").and_then(Value::as_str) {
                eprintln!("note: {}", term_safe_line(note));
            }
        }
        DocCmd::Video { path, media, name } => {
            let options = ops::MediaOptions {
                name: name.as_deref(),
                index: media.index,
                width: None,
                keep_empty_start: media.keep_empty_start,
            };
            let out = ops::insert_media(ctx, &path, "video", media.source()?, options).await?;
            print_media(ctx, &out);
        }
        DocCmd::Image { path, media, width } => {
            let options = ops::MediaOptions {
                name: None,
                index: media.index,
                width,
                keep_empty_start: media.keep_empty_start,
            };
            let out = ops::insert_media(ctx, &path, "image", media.source()?, options).await?;
            print_media(ctx, &out);
        }
        DocCmd::RmBlock { path, block_ids } => {
            let out = ops::remove(ctx, &path, &block_ids).await?;
            if ctx.json {
                print_json(&out);
            } else {
                let n = out
                    .get("removed")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                println!("Removed {n} block(s), counting the ones inside them.");
            }
        }
        DocCmd::Add(args) => slash::run(ctx, *args).await?,
        DocCmd::SetText(args) => modify::run_set_text(ctx, args).await?,
        DocCmd::MoveBlock(args) => modify::run_move(ctx, args).await?,
        DocCmd::Comment(cmd) => comment::run(ctx, cmd).await?,
        DocCmd::TextColor(args) => {
            actions::run_text_colour(ctx, args, actions::Layer::Text).await?
        }
        DocCmd::TextBackground(args) => {
            actions::run_text_colour(ctx, args, actions::Layer::Background).await?
        }
        DocCmd::BlockBackground(args) => actions::run_block_background(ctx, args).await?,
        DocCmd::CalloutTextColor(args) => actions::run_callout_text_colour(ctx, args).await?,
        DocCmd::CalloutIcon(args) => callout_icon::run(ctx, args).await?,
        DocCmd::Font(args) => font::run(ctx, args).await?,
        DocCmd::ImageWidth(args) => actions::run_image_width(ctx, args).await?,
        DocCmd::Align(args) => actions::run_align(ctx, args).await?,
        DocCmd::Duplicate(args) => actions::run_duplicate(ctx, args).await?,
        DocCmd::TurnInto(args) => actions::run_turn_into(ctx, args).await?,
        DocCmd::Table(args) => layout::run_table(ctx, args).await?,
        DocCmd::Toggle(args) => layout::run_toggle(ctx, args).await?,
        DocCmd::Columns(args) => layout::run_columns(ctx, args).await?,
        DocCmd::Link(args) => actions::run_link(ctx, args).await?,
    }
    Ok(())
}

fn written_to(path: &str, document_id: &str) -> Result<String> {
    Ok(match ops::row_id_of(path)? {
        Some(row) => format!("{}{row} (document {document_id})", ops::ROW_PREFIX),
        None => document_id.to_string(),
    })
}

fn print_media(ctx: &Ctx, out: &Value) {
    if ctx.json {
        print_json(out);
        return;
    }
    let s = |k: &str| {
        out.get(k)
            .map(|v| v.as_str().map_or(v.to_string(), str::to_string))
            .unwrap_or_default()
    };
    let url = out
        .get("data")
        .and_then(|d| d.get("url"))
        .and_then(Value::as_str)
        .unwrap_or("");
    println!(
        "{}",
        term_safe_line(&format!(
            "Added {} block {} at index {}: {url}",
            s("type"),
            s("block_id"),
            s("index")
        ))
    );
}
