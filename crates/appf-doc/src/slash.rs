use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use appf_core::checks::{is_web_address, web_address_with_scheme};
use appf_core::collab::refuse_nested_value;
use appf_core::ctx::{is_uuid, refuse_an_empty_path};
use appf_core::delta::DeltaOp;
use appf_core::icon::IconColor;
use appf_core::markdown::{
    parse_content_to_blocks, parse_rich_text, parse_rich_text_checked, Block,
};
use appf_core::mention::{add_reminder, timed_reminder_without_time};
use appf_core::mention_lookup::{with_block_of_people, Mentions};
use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::symbols::ops_with_typed_symbols;
use appf_core::text_input::{read_text_file, read_text_from};
use appf_core::{Ctx, Error, Method, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Map as JsonMap, Value};
use yrs::types::text::TextPrelim;
use yrs::types::{Attrs, Delta};
use yrs::{
    Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, Text, Transact,
    TransactionMut,
};

use crate::blank::blank_start;
use crate::callout_icon::CalloutIcon;
use crate::database::{self, view_to_copy, Layout, SourceDatabase};
use crate::edit::{self, map_str, parts, Parts};
use crate::ops::{self, Source};
use appf_core::view_create::{add_database_view, view_id_of};

pub const INLINE_CHAR: &str = "$";

pub const MERMAID_SAMPLE: &str = "graph TD\n  Mermaid --> Diagram";

pub const CALLOUT_ICON: &str = "📌";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Kind {
    #[value(alias = "paragraph", help = "Plain paragraph")]
    Text,
    #[value(alias = "h1", help = "Heading 1")]
    Heading1,
    #[value(alias = "h2", help = "Heading 2")]
    Heading2,
    #[value(alias = "h3", help = "Heading 3")]
    Heading3,
    #[value(alias = "bullet", help = "Bulleted list item")]
    BulletedList,
    #[value(alias = "numbered", help = "Numbered list item")]
    NumberedList,
    #[value(
        alias = "todo-list",
        alias = "to-do",
        help = "To-do list item. --checked ticks it"
    )]
    Todo,
    #[value(
        alias = "toggle",
        help = "Toggle list: a line that folds what is under it"
    )]
    ToggleList,
    #[value(help = "Toggle heading 1")]
    ToggleHeading1,
    #[value(help = "Toggle heading 2")]
    ToggleHeading2,
    #[value(help = "Toggle heading 3")]
    ToggleHeading3,
    #[value(help = "Quote")]
    Quote,
    #[value(help = "Callout. --icon sets the emoji or the icon in front")]
    Callout,
    #[value(
        help = "Code block. Code from TEXT, --file or standard input; --language names the language"
    )]
    Code,
    #[value(help = "Mermaid diagram (a code block with the language `mermaid`; web app only)")]
    Mermaid,
    #[value(help = "Divider line")]
    Divider,
    #[value(
        alias = "math-equation",
        alias = "equation",
        help = "Math equation block. Formula from --formula or TEXT"
    )]
    Math,
    #[value(
        help = "Image, from --url or --file (the same as `doc image`); without them an empty image block, to fill in the app"
    )]
    Image,
    #[value(
        help = "Video, from --url or --file (the same as `doc video`); without them an empty one"
    )]
    Video,
    #[value(
        help = "Audio player, from --url or --file (the web app's Audio); without them an empty one"
    )]
    Audio,
    #[value(
        help = "File attachment, from --url or --file. Any file, a PDF too; without them an empty one"
    )]
    File,
    #[value(
        alias = "pdf-embed",
        help = "PDF shown and readable in the page, from --url or --file (the web app's PDF Embed); without them an empty one"
    )]
    Pdf,
    #[value(
        alias = "link-preview",
        help = "Link preview card for --url (the web app calls it Bookmark)"
    )]
    Bookmark,
    #[value(help = "Embedded link for --url")]
    Embed,
    #[value(
        alias = "photo-gallery",
        alias = "multi-image",
        help = "Photo gallery, from one or more --url and --file"
    )]
    Gallery,
    #[value(help = "Outline: the table of contents of the page")]
    Outline,
    #[value(
        help = "2 to 10 columns side by side (--count). --text, once per column, gives the Markdown of each"
    )]
    Columns,
    #[value(
        alias = "simple-table",
        help = "Table: empty with --rows and --cols, or filled from a Markdown table in TEXT, --file or standard input"
    )]
    Table,
    #[value(
        alias = "subpage",
        help = "New page under this page, and the block that shows it. TEXT is its name"
    )]
    SubPage,
    #[value(
        alias = "link-to-page",
        alias = "linked-doc",
        help = "Paragraph with a link to the page --page (the apps' \"Link to page\")"
    )]
    PageLink,
    #[value(help = "Paragraph with a date (--date, default today)")]
    Date,
    #[value(help = "Paragraph with an inline formula (--formula)")]
    InlineMath,
    #[value(help = "New grid database inside the page")]
    Grid,
    #[value(alias = "kanban", help = "New board (Kanban) database inside the page")]
    Board,
    #[value(help = "New calendar database inside the page")]
    Calendar,
    #[value(help = "Grid view of the database --db, shown inside the page")]
    LinkedGrid,
    #[value(
        alias = "linked-kanban",
        help = "Board view of the database --db, shown inside the page"
    )]
    LinkedBoard,
    #[value(help = "Calendar view of the database --db, shown inside the page")]
    LinkedCalendar,
    #[value(help = "New timeline database inside the page")]
    Timeline,
    #[value(help = "Timeline view of the database --db, shown inside the page")]
    LinkedTimeline,
    #[value(help = "New database inside the page, shown as an empty dashboard")]
    Dashboard,
    #[value(
        help = "Dashboard of the database --db, shown inside the page: empty, or a copy of the dashboard --db names"
    )]
    LinkedDashboard,
    #[value(help = "New list database inside the page")]
    List,
    #[value(help = "List view of the database --db, shown inside the page")]
    LinkedList,
    #[value(
        alias = "database-gallery",
        help = "New gallery database inside the page. `gallery` is the photo gallery"
    )]
    GalleryDatabase,
    #[value(help = "Gallery view of the database --db, shown inside the page")]
    LinkedGallery,
    #[value(help = "New feed database inside the page")]
    Feed,
    #[value(help = "Feed view of the database --db, shown inside the page")]
    LinkedFeed,
    #[value(help = "New chart database inside the page")]
    Chart,
    #[value(help = "Chart view of the database --db, shown inside the page")]
    LinkedChart,
}

impl Kind {
    pub fn name(self) -> String {
        self.to_possible_value()
            .map(|v| v.get_name().to_string())
            .unwrap_or_default()
    }

    fn options(self) -> &'static [&'static str] {
        use Kind::*;
        match self {
            Text | Heading1 | Heading2 | Heading3 | BulletedList | NumberedList | Quote => {
                &["TEXT"]
            }
            ToggleList | ToggleHeading1 | ToggleHeading2 | ToggleHeading3 => {
                &["TEXT", "--collapsed"]
            }
            Todo => &["TEXT", "--checked"],
            Callout => &["TEXT", "--icon", "--color"],
            Code => &["TEXT", "--language", "--file"],
            Mermaid => &["TEXT", "--file"],
            Divider | Outline => &[],
            Math => &["TEXT", "--formula"],
            Image => &["--url", "--file", "--width"],
            Gallery => &["--url", "--file"],
            Video | Audio | File | Pdf => &["--url", "--file", "--name"],
            Bookmark | Embed => &["--url"],
            Columns => &["--cols", "--text"],
            Table => &["TEXT", "--file", "--rows", "--cols"],
            SubPage | Grid | Board | Calendar | Timeline | Dashboard | List | GalleryDatabase
            | Feed | Chart => &["TEXT", "--name"],
            PageLink => &["TEXT", "--page"],
            Date => &["TEXT", "--date", "--reminder"],
            InlineMath => &["TEXT", "--formula"],
            LinkedGrid | LinkedBoard | LinkedCalendar | LinkedTimeline | LinkedDashboard
            | LinkedList | LinkedGallery | LinkedFeed | LinkedChart => &["TEXT", "--name", "--db"],
        }
    }

    fn database(self) -> Option<(Layout, bool)> {
        Some(match self {
            Kind::Grid => (Layout::Grid, false),
            Kind::Board => (Layout::Board, false),
            Kind::Calendar => (Layout::Calendar, false),
            Kind::Timeline => (Layout::Timeline, false),
            Kind::Dashboard => (Layout::Dashboard, false),
            Kind::List => (Layout::List, false),
            Kind::GalleryDatabase => (Layout::Gallery, false),
            Kind::Feed => (Layout::Feed, false),
            Kind::Chart => (Layout::Chart, false),
            Kind::LinkedGrid => (Layout::Grid, true),
            Kind::LinkedBoard => (Layout::Board, true),
            Kind::LinkedCalendar => (Layout::Calendar, true),
            Kind::LinkedTimeline => (Layout::Timeline, true),
            Kind::LinkedDashboard => (Layout::Dashboard, true),
            Kind::LinkedList => (Layout::List, true),
            Kind::LinkedGallery => (Layout::Gallery, true),
            Kind::LinkedFeed => (Layout::Feed, true),
            Kind::LinkedChart => (Layout::Chart, true),
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Args)]
pub struct AddArgs {
    #[arg(help = crate::PATH_HELP)]
    pub path: String,
    #[arg(value_enum, help = "The slash-menu item to add")]
    pub kind: Kind,
    #[arg(
        allow_hyphen_values = true,
        help = "The text of the block; Markdown marks such as **bold** work, and mentions, dates and formulas inside the line (see below). For `code` and `table`, `-` reads standard input"
    )]
    pub text: Option<String>,
    #[arg(
        long,
        value_name = "N",
        help = "Top-level position, 0 is the top. Default: the end"
    )]
    pub index: Option<u32>,
    #[arg(long, help = "todo: start with the box ticked")]
    pub checked: bool,
    #[arg(
        long,
        help = "toggle-list, toggle-heading1 to 3: start folded. `appf doc toggle` folds and unfolds one that exists"
    )]
    pub collapsed: bool,
    #[arg(
        long,
        value_name = "EMOJI|GROUP/NAME",
        help = "callout: the emoji in front, exactly one (a joined emoji, a flag or a keycap counts as one), or an icon of the web app's Icon tab, such as interface_essential/text-flow-rows. Default: the pin the desktop app uses"
    )]
    pub icon: Option<Box<str>>,
    #[arg(
        long,
        value_enum,
        requires = "icon",
        help = "callout: colour of an --icon GROUP/NAME, one of the web app's twelve. Without it the icon has the colour that goes with the callout"
    )]
    pub color: Option<IconColor>,
    #[arg(
        long,
        value_name = "LANG",
        help = "code: the language, for example rust"
    )]
    pub language: Option<Box<str>>,
    #[arg(
        long,
        value_name = "LOCAL",
        help = "file, image, video, audio, pdf, gallery: a local file to upload. code, mermaid: read the text from this file. table: read the Markdown table from this file"
    )]
    pub file: Vec<PathBuf>,
    #[arg(
        long,
        help = "file, image, video, audio, pdf, bookmark, embed, gallery: a link on the web"
    )]
    pub url: Vec<String>,
    #[arg(
        long,
        value_name = "PIXELS",
        value_parser = image_width,
        allow_negative_numbers = true,
        help = "image: its width in the page, in pixels; decimals such as 347.65 are kept, as the web app keeps them. Default: the width of the text"
    )]
    pub width: Option<f64>,
    #[arg(
        long,
        allow_hyphen_values = true,
        help = "math, inline-math: the formula in LaTeX"
    )]
    pub formula: Option<Box<str>>,
    #[arg(
        long,
        allow_hyphen_values = true,
        help = "file, video, audio, pdf: the name shown. sub-page and databases: the name of the new page"
    )]
    pub name: Option<String>,
    #[arg(
        long,
        value_name = "R",
        help = "table: number of rows of an empty table. Default 2"
    )]
    pub rows: Option<u32>,
    #[arg(
        long,
        visible_alias = "count",
        value_name = "C",
        help = "table: number of columns of an empty table, default 2. columns: how many, 2 to 10; default 2, or one per --text"
    )]
    pub cols: Option<u32>,
    #[arg(
        long = "text",
        value_name = "MARKDOWN",
        allow_hyphen_values = true,
        help = "columns: the Markdown of one column. Give it once per column, from left to right"
    )]
    pub column_text: Vec<String>,
    #[arg(
        long,
        value_name = "PATH",
        help = "page-link: Space/Page path or view id of the page to link to"
    )]
    pub page: Option<String>,
    #[arg(
        long,
        help = "date: YYYY-MM-DD, or YYYY-MM-DDTHH:MM to show a time too, in the time zone of this computer unless it ends with Z or an offset such as -05:00. Default: today"
    )]
    pub date: Option<Box<str>>,
    #[arg(
        long,
        value_name = "WHEN",
        help = "date: set a reminder, as the date picker of the web app: atTimeOfEvent, fiveMinsBefore, tenMinsBefore, fifteenMinsBefore, thirtyMinsBefore, oneHourBefore, twoHoursBefore (these need a time in --date), onDayOfEvent, oneDayBefore, twoDaysBefore, oneWeekBefore"
    )]
    pub reminder: Option<Box<str>>,
    #[arg(long, help = crate::NOTIFY_HELP)]
    pub notify: bool,
    #[arg(
        long,
        value_name = "PATH",
        help = "linked-grid and the other linked kinds: path or view id of the database to show"
    )]
    pub db: Option<String>,
    #[arg(long, help = crate::SMART_SYMBOLS_HELP)]
    pub smart_symbols: bool,
    #[arg(long, help = crate::KEEP_EMPTY_START_HELP)]
    pub keep_empty_start: bool,
}

pub fn image_width(text: &str) -> std::result::Result<f64, String> {
    match text.trim().parse::<f64>() {
        Ok(width) if width.is_finite() && width > 0.0 => Ok(width),
        _ => Err("give the width in pixels, a number above 0 such as 320 or 347.65".into()),
    }
}

impl AddArgs {
    pub fn new(path: impl Into<String>, kind: Kind) -> Self {
        Self {
            path: path.into(),
            kind,
            text: None,
            index: None,
            checked: false,
            collapsed: false,
            icon: None,
            color: None,
            language: None,
            file: Vec::new(),
            url: Vec::new(),
            width: None,
            formula: None,
            name: None,
            rows: None,
            cols: None,
            column_text: Vec::new(),
            page: None,
            date: None,
            reminder: None,
            notify: false,
            db: None,
            smart_symbols: false,
            keep_empty_start: false,
        }
    }

    pub fn check_options(&self) -> Result<()> {
        let given = [
            ("TEXT", self.text.is_some()),
            ("--checked", self.checked),
            ("--collapsed", self.collapsed),
            ("--icon", self.icon.is_some()),
            ("--color", self.color.is_some()),
            ("--language", self.language.is_some()),
            ("--file", !self.file.is_empty()),
            ("--url", !self.url.is_empty()),
            ("--width", self.width.is_some()),
            ("--formula", self.formula.is_some()),
            ("--name", self.name.is_some()),
            ("--rows", self.rows.is_some()),
            ("--cols", self.cols.is_some()),
            ("--text", !self.column_text.is_empty()),
            ("--page", self.page.is_some()),
            ("--date", self.date.is_some()),
            ("--reminder", self.reminder.is_some()),
            ("--db", self.db.is_some()),
        ];
        let allowed = self.kind.options();
        for (name, set) in given {
            if set && !allowed.contains(&name) {
                let takes = if allowed.is_empty() {
                    "no arguments besides --index".to_string()
                } else {
                    allowed.join(", ")
                };
                return Err(Error::Validation(format!(
                    "{name} does not go with `{}`. It takes: {takes}.",
                    self.kind.name()
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockSpec {
    pub ty: String,
    pub data: Value,
    pub text: Option<Vec<DeltaOp>>,
    pub children: Vec<BlockSpec>,
}

impl BlockSpec {
    pub fn bare(ty: &str, data: Value) -> Self {
        Self {
            ty: ty.to_string(),
            data,
            text: None,
            children: Vec::new(),
        }
    }

    pub fn with_text(ty: &str, data: Value, text: Vec<DeltaOp>) -> Self {
        Self {
            ty: ty.to_string(),
            data,
            text: Some(text),
            children: Vec::new(),
        }
    }

    pub fn container(ty: &str, data: Value, children: Vec<BlockSpec>) -> Self {
        Self {
            ty: ty.to_string(),
            data,
            text: None,
            children,
        }
    }
}

pub fn spec_with_typed_symbols(spec: &mut BlockSpec) {
    if let (false, Some(text)) = (spec.ty == "code", spec.text.as_mut()) {
        ops_with_typed_symbols(text);
    }
    for child in &mut spec.children {
        spec_with_typed_symbols(child);
    }
}

pub fn rich(text: &str) -> Vec<DeltaOp> {
    if text.is_empty() {
        return Vec::new();
    }
    parse_rich_text(text)
        .into_iter()
        .filter(|op| !op.insert.is_empty())
        .collect()
}

pub fn text_spec(kind: Kind, text: &str, checked: bool, icon: Option<&str>) -> Option<BlockSpec> {
    let (ty, data) = match kind {
        Kind::Text => ("paragraph", json!({})),
        Kind::Heading1 => ("heading", json!({"level": 1})),
        Kind::Heading2 => ("heading", json!({"level": 2})),
        Kind::Heading3 => ("heading", json!({"level": 3})),
        Kind::BulletedList => ("bulleted_list", json!({})),
        Kind::NumberedList => ("numbered_list", json!({})),
        Kind::Todo => ("todo_list", json!({"checked": checked})),
        Kind::ToggleList => ("toggle_list", json!({"collapsed": false})),
        Kind::ToggleHeading1 => ("toggle_list", json!({"collapsed": false, "level": 1})),
        Kind::ToggleHeading2 => ("toggle_list", json!({"collapsed": false, "level": 2})),
        Kind::ToggleHeading3 => ("toggle_list", json!({"collapsed": false, "level": 3})),
        Kind::Quote => ("quote", json!({})),
        Kind::Callout => (
            "callout",
            json!({"icon": icon.unwrap_or(CALLOUT_ICON), "icon_type": "emoji"}),
        ),
        _ => return None,
    };
    Some(BlockSpec::with_text(ty, data, rich(text)))
}

pub fn callout_spec(text: &str, icon: Option<&str>, color: Option<IconColor>) -> Result<BlockSpec> {
    let named = match icon
        .map(|icon| CalloutIcon::read(icon, color))
        .transpose()?
    {
        Some(icon @ CalloutIcon::Named(..)) => Some(icon.data()?),
        _ => None,
    };
    let data = match named {
        Some(data) => Value::Object(data),
        None => json!({"icon": icon.unwrap_or(CALLOUT_ICON), "icon_type": "emoji"}),
    };
    Ok(BlockSpec::with_text("callout", data, rich(text)))
}

pub fn empty_media_spec(kind: Kind) -> BlockSpec {
    let data = match kind {
        Kind::Image | Kind::Video => json!({"url": "", "align": "center"}),
        Kind::Audio => json!({"url": "", "url_type": "network"}),
        _ => json!({}),
    };
    BlockSpec::bare(&kind.name(), data)
}

pub fn code_spec(code: &str, language: Option<&str>) -> BlockSpec {
    let data = match language {
        Some(l) => json!({"language": l}),
        None => json!({}),
    };
    let text = if code.is_empty() {
        Vec::new()
    } else {
        vec![DeltaOp::plain(code)]
    };
    BlockSpec::with_text("code", data, text)
}

pub fn divider_spec() -> BlockSpec {
    BlockSpec::bare("divider", json!({}))
}

pub fn math_spec(formula: &str) -> BlockSpec {
    BlockSpec::bare("math_equation", json!({"formula": formula}))
}

pub fn file_spec(url: &str, name: &str, uploaded: bool, uploaded_at_ms: i64) -> BlockSpec {
    BlockSpec::bare(
        "file",
        json!({
            "url": url,
            "name": name,
            "uploaded_at": uploaded_at_ms,
            "url_type": if uploaded { 2 } else { 1 },
        }),
    )
}

pub fn audio_spec(url: &str, name: &str, uploaded: bool, uploaded_at_ms: i64) -> BlockSpec {
    BlockSpec::bare(
        "audio",
        json!({
            "url": url,
            "name": name,
            "uploaded_at": uploaded_at_ms,
            "url_type": if uploaded { "cloud" } else { "network" },
            "retry_local_url": "",
            "pending_upload_id": "",
            "upload_error": false,
            "upload_error_code": null,
        }),
    )
}

pub fn pdf_spec(url: &str, name: &str, uploaded: bool, uploaded_at_ms: i64) -> BlockSpec {
    let mut data = json!({
        "url": url,
        "name": name,
        "uploaded_at": uploaded_at_ms,
        "url_type": if uploaded { "cloud" } else { "network" },
        "retry_local_url": "",
        "pending_upload_id": "",
    });
    if let (false, Some(map)) = (uploaded, data.as_object_mut()) {
        map.insert("needPassword".into(), json!(false));
        map.insert("upload_error".into(), json!(false));
    }
    BlockSpec::bare("pdf", data)
}

pub fn link_preview_spec(url: &str, preview_type: &str) -> BlockSpec {
    BlockSpec::bare(
        "link_preview",
        json!({"url": url, "preview_type": preview_type}),
    )
}

pub fn gallery_spec(images: &[(String, bool)]) -> BlockSpec {
    let images: Vec<Value> = images
        .iter()
        .map(|(url, uploaded)| json!({"url": url, "type": if *uploaded { 1 } else { 2 }}))
        .collect();
    BlockSpec::bare("multi_image", json!({"images": images, "layout": 0}))
}

pub fn outline_spec() -> BlockSpec {
    BlockSpec::bare("outline", json!({}))
}

fn empty_paragraph() -> BlockSpec {
    BlockSpec::with_text("paragraph", json!({}), Vec::new())
}

pub fn spec_of(block: &Block) -> BlockSpec {
    let mut data = block.data.clone();
    let delta = data.as_object_mut().and_then(|map| map.remove("delta"));
    let text = delta.map(|delta| {
        serde_json::from_value::<Vec<DeltaOp>>(delta)
            .unwrap_or_default()
            .into_iter()
            .filter(|op| !op.insert.is_empty())
            .collect()
    });
    BlockSpec {
        ty: block.ty.clone(),
        data,
        text,
        children: block.children.iter().map(spec_of).collect(),
    }
}

pub fn markdown_specs(markdown: &str) -> Result<Vec<BlockSpec>> {
    let blocks = parse_content_to_blocks(markdown.trim(), "markdown").map_err(Error::Validation)?;
    Ok(blocks.iter().map(spec_of).collect())
}

pub fn columns_spec(n: u32) -> BlockSpec {
    let ratio = 1.0 / f64::from(n.max(1));
    let columns = (0..n)
        .map(|_| {
            BlockSpec::container(
                "simple_column",
                json!({"ratio": ratio}),
                vec![empty_paragraph()],
            )
        })
        .collect();
    BlockSpec::container("simple_columns", json!({}), columns)
}

pub fn columns_with(n: u32, texts: &[String]) -> Result<BlockSpec> {
    let mut spec = columns_spec(n);
    for (column, text) in spec.children.iter_mut().zip(texts) {
        let inside = markdown_specs(text)?;
        if !inside.is_empty() {
            column.children = inside;
        }
    }
    Ok(spec)
}

pub const MAX_COLUMNS: u32 = 10;

pub const TABLE_MAX_ROWS: usize = 100;

pub const TABLE_MAX_COLS: usize = 50;

pub fn table_from_markdown(markdown: &str) -> Result<BlockSpec> {
    let mut specs = markdown_specs(markdown)?;
    let table = match (specs.pop(), specs.is_empty()) {
        (Some(table), true) if table.ty == "simple_table" => table,
        _ => {
            return Err(Error::Validation(
                "That is not one Markdown table. Write a header row, a line of dashes, then the rows:\n| Name | Price |\n| --- | --- |\n| Tea | 2 |".into(),
            ))
        }
    };
    let cols = table.children.first().map_or(0, |row| row.children.len());
    if table.children.len() > TABLE_MAX_ROWS || cols > TABLE_MAX_COLS {
        return Err(Error::Validation(format!(
            "The table has {} rows and {cols} columns. `table` takes up to {TABLE_MAX_ROWS} rows and {TABLE_MAX_COLS} columns. Split it into smaller tables, or add it with `appf doc append <PATH>`, which has no such limit.",
            table.children.len()
        )));
    }
    Ok(BlockSpec {
        data: json!({"enable_header_row": true}),
        ..table
    })
}

pub fn table_spec(rows: u32, cols: u32) -> BlockSpec {
    let row = |_| {
        let cells = (0..cols)
            .map(|_| BlockSpec::container("simple_table_cell", json!({}), vec![empty_paragraph()]))
            .collect();
        BlockSpec::container("simple_table_row", json!({}), cells)
    };
    BlockSpec::container("simple_table", json!({}), (0..rows).map(row).collect())
}

pub fn sub_page_spec(view_id: &str) -> BlockSpec {
    BlockSpec::bare("sub_page", json!({"view_id": view_id}))
}

pub fn database_spec(
    ty: &str,
    parent_id: &str,
    view_id: &str,
    database_id: Option<&str>,
) -> BlockSpec {
    let mut data = json!({"parent_id": parent_id, "view_id": view_id});
    if let (Some(db), Some(map)) = (database_id, data.as_object_mut()) {
        map.insert("view_ids".into(), json!([view_id]));
        map.insert("database_id".into(), json!(db));
    }
    BlockSpec::bare(ty, data)
}

fn inline_op(attributes: Value) -> DeltaOp {
    let attributes = match attributes {
        Value::Object(map) => map,
        _ => JsonMap::new(),
    };
    DeltaOp::with_attributes(INLINE_CHAR, attributes)
}

fn inline_spec(before: &str, item: DeltaOp) -> BlockSpec {
    let mut ops = rich(before);
    ops.push(item);
    BlockSpec::with_text("paragraph", json!({}), ops)
}

pub fn page_link_spec(before: &str, page_id: &str) -> BlockSpec {
    inline_spec(
        before,
        inline_op(json!({"mention": {"type": "page", "page_id": page_id}})),
    )
}

pub fn date_spec(before: &str, date: &str, include_time: bool) -> BlockSpec {
    date_mention_spec(
        before,
        json!({"type": "date", "date": date, "include_time": include_time}),
    )
}

pub fn date_mention_spec(before: &str, mention: Value) -> BlockSpec {
    inline_spec(before, inline_op(json!({ "mention": mention })))
}

pub fn inline_math_spec(before: &str, formula: &str) -> BlockSpec {
    inline_spec(before, inline_op(json!({"formula": formula})))
}

pub fn utc_date(unix_secs: i64) -> (i64, i64, i64) {
    let z = unix_secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

pub fn date_value(input: Option<&str>, today: (i64, i64, i64)) -> Result<(String, bool)> {
    let Some(input) = input else {
        let (y, m, d) = today;
        return Ok((format!("{y:04}-{m:02}-{d:02}T00:00:00.000"), false));
    };
    appf_core::mention::date_value(input).map_err(Error::Validation)
}

fn json_to_any(value: &Value) -> Result<Any> {
    Ok(match value {
        Value::Null => Any::Null,
        Value::Bool(b) => Any::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Any::from(i),
            None if n.is_u64() => {
                return Err(Error::Other(format!(
                    "The number {n} is too large for the document."
                )))
            }
            None => Any::from(n.as_f64().unwrap_or_default()),
        },
        Value::String(s) => Any::from(s.as_str()),
        Value::Array(items) => Any::Array(
            items
                .iter()
                .map(json_to_any)
                .collect::<Result<Vec<_>>>()?
                .into(),
        ),
        Value::Object(map) => {
            let mut out = std::collections::HashMap::with_capacity(map.len());
            for (key, value) in map {
                out.insert(key.clone(), json_to_any(value)?);
            }
            Any::Map(Arc::new(out))
        }
    })
}

fn delta_of(ops: &[DeltaOp]) -> Result<Vec<Delta<In>>> {
    let mut delta = Vec::new();
    for op in ops {
        if op.insert.is_empty() {
            continue;
        }
        let attrs = match &op.attributes {
            Some(map) if !map.is_empty() => {
                let mut out = Attrs::new();
                for (key, value) in map {
                    out.insert(Arc::from(key.as_str()), json_to_any(value)?);
                }
                Some(Box::new(out))
            }
            _ => None,
        };
        delta.push(Delta::Inserted(In::from(op.insert.as_str()), attrs));
    }
    Ok(delta)
}

struct Writer<'a> {
    blocks: &'a MapRef,
    children_map: &'a MapRef,
    text_map: &'a MapRef,
}

impl Writer<'_> {
    fn write(&self, txn: &mut TransactionMut, spec: &BlockSpec, parent: &str) -> Result<String> {
        let id = edit::new_block_id();
        let data = serde_json::to_string(&spec.data)?;
        let delta = spec
            .text
            .as_deref()
            .map(|ops| delta_of(&with_block_of_people(ops, &id)))
            .transpose()?;
        let mut child_ids = Vec::with_capacity(spec.children.len());
        for child in &spec.children {
            child_ids.push(In::from(self.write(txn, child, &id)?));
        }
        let (external_id, external_type) = match delta {
            Some(_) => (In::from(id.as_str()), In::from("text")),
            None => (In::Any(Any::Null), In::Any(Any::Null)),
        };
        let fields: Vec<(&str, In)> = vec![
            ("id", In::from(id.as_str())),
            ("ty", In::from(spec.ty.as_str())),
            ("parent", In::from(parent)),
            ("children", In::from(id.as_str())),
            ("data", In::from(data)),
            ("external_id", external_id),
            ("external_type", external_type),
        ];
        self.blocks
            .insert(txn, id.as_str(), MapPrelim::from_iter(fields));
        self.children_map
            .insert(txn, id.as_str(), ArrayPrelim::from(child_ids));
        if let Some(delta) = delta {
            let text = self.text_map.insert(txn, id.as_str(), TextPrelim::new(""));
            if !delta.is_empty() {
                text.apply_delta(txn, delta);
            }
        }
        Ok(id)
    }
}

pub(crate) fn refuse_unknown_text_map(doc: &Doc, p: &Parts) -> Result<()> {
    if p.text_map.is_none() {
        let txn = doc.transact();
        if let Some(existing) = p.meta.get(&txn, "text_map") {
            refuse_nested_value(&existing, &txn, "The document's text map")?;
        }
    }
    Ok(())
}

pub(crate) fn write_spec(
    txn: &mut TransactionMut,
    p: &Parts,
    spec: &BlockSpec,
    parent: &str,
) -> Result<String> {
    let text_map = match p.meta.get(txn, "text_map") {
        Some(Out::YMap(map)) => map,
        _ => p.meta.insert(
            txn,
            "text_map",
            MapPrelim::from_iter(Vec::<(&str, In)>::new()),
        ),
    };
    let writer = Writer {
        blocks: &p.blocks,
        children_map: &p.children_map,
        text_map: &text_map,
    };
    writer.write(txn, spec, parent)
}

pub fn insert_tree(doc: &Doc, spec: &BlockSpec, index: Option<u32>) -> Result<(String, u32)> {
    if spec.text.is_none() && spec.children.is_empty() {
        return edit::insert_media_block(doc, &spec.ty, &spec.data, index);
    }
    let p = parts(doc)?;
    refuse_unknown_text_map(doc, &p)?;
    let mut txn = doc.transact_mut();
    let id = write_spec(&mut txn, &p, spec, &p.page_id)?;
    let len = p.root.len(&txn);
    let at = index.map_or(len, |i| i.min(len));
    p.root.insert(&mut txn, at, In::from(id.as_str()));
    txn.commit();
    Ok((id, at))
}

fn is_default_data(key: &str, value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Bool(true) => false,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => {
            text.is_empty()
                || matches!(
                    (key, text.as_str()),
                    ("align", "left") | ("textDirection", "ltr")
                )
        }
        Value::Array(items) => items.is_empty(),
        Value::Object(entries) => entries.is_empty(),
    }
}

pub(crate) fn is_empty_paragraph(p: &Parts, txn: &impl ReadTxn, id: &str) -> bool {
    let Some(Out::YMap(block)) = p.blocks.get(txn, id) else {
        return false;
    };
    if map_str(&block, txn, "ty").as_deref() != Some("paragraph") {
        return false;
    }
    let data = map_str(&block, txn, "data").unwrap_or_default();
    let holds_data = match serde_json::from_str::<Value>(&data) {
        Ok(Value::Object(map)) => map.iter().any(|(key, value)| !is_default_data(key, value)),
        Ok(_) | Err(_) => !data.is_empty(),
    };
    let child_list = map_str(&block, txn, "children").and_then(|key| p.children_map.get(txn, &key));
    let holds_children = match child_list {
        Some(Out::YArray(kids)) => kids.len(txn) > 0,
        Some(_) => true,
        None => false,
    };
    let text = match (&p.text_map, map_str(&block, txn, "external_id")) {
        (Some(texts), Some(key)) => texts.get(txn, &key),
        _ => None,
    };
    let holds_text = match text {
        Some(Out::YText(text)) => text.len(txn) > 0,
        Some(_) => true,
        None => false,
    };
    !holds_data && !holds_children && !holds_text
}

pub fn drop_blank_start(doc: &Doc, blank: Option<&str>, at: u32) -> Result<u32> {
    match blank {
        Some(id) => {
            edit::remove_blocks(doc, &[id.to_string()])?;
            Ok(0)
        }
        None => Ok(at),
    }
}

pub(crate) fn insert_in_place_of_blank_start(
    doc: &Doc,
    document_id: &str,
    spec: &BlockSpec,
    index: Option<u32>,
    keep_empty_start: bool,
) -> Result<(String, u32, Option<String>)> {
    let blank = if keep_empty_start {
        None
    } else {
        blank_start(doc, document_id)?
    };
    let (block_id, at) = insert_tree(doc, spec, index)?;
    let at = drop_blank_start(doc, blank.as_deref(), at)?;
    Ok((block_id, at, blank))
}

fn local_today() -> (i64, i64, i64) {
    let secs = ops::now_ms() / 1000;
    #[cfg(unix)]
    {
        let time = secs as libc::time_t;
        let tm = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            (!libc::localtime_r(&time, &mut tm).is_null()).then_some(tm)
        };
        if let Some(tm) = tm {
            return (
                i64::from(tm.tm_year) + 1900,
                i64::from(tm.tm_mon) + 1,
                i64::from(tm.tm_mday),
            );
        }
    }
    utc_date(secs)
}

pub(crate) fn check_link(url: &str) -> Result<()> {
    if is_web_address(url) {
        Ok(())
    } else {
        Err(Error::Validation(format!(
            "'{url}' is not an http(s) link. Use --file for a local file."
        )))
    }
}

pub const AUDIO_EXTENSIONS: [&str; 10] = [
    "mp3", "mpga", "wav", "ogg", "flac", "aac", "wma", "alac", "aiff", "m4a",
];

fn extension_of(source: &Source<'_>) -> String {
    let name = match source {
        Source::File(file) => file.to_string_lossy().into_owned(),
        Source::Url(url) => url.split(['?', '#']).next().unwrap_or_default().to_string(),
    };
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| !ext.contains('/'))
        .unwrap_or_default()
}

fn check_media_type(kind: Kind, source: &Source<'_>) -> Result<()> {
    let ext = extension_of(source);
    let what = match source {
        Source::File(_) => "file",
        Source::Url(_) => "link",
    };
    match kind {
        Kind::Audio if !AUDIO_EXTENSIONS.contains(&ext.as_str()) => Err(Error::Validation(format!(
            "The {what} is not an audio file: `audio` takes .{}, as the web app does. Use `file` for an attachment{}.",
            AUDIO_EXTENSIONS.join(", ."),
            if what == "link" { " or `bookmark` for a link card" } else { "" }
        ))),
        Kind::Pdf if ext != "pdf" => Err(Error::Validation(format!(
            "The {what} is not a PDF: `pdf` takes a .pdf, as the web app does. Use `file` for an attachment{}.",
            if what == "link" { " or `bookmark` for a link card" } else { "" }
        ))),
        _ => Ok(()),
    }
}

pub(crate) fn check_file(file: &Path) -> Result<()> {
    if file.is_file() {
        Ok(())
    } else {
        Err(Error::Validation(format!("No file at {}.", file.display())))
    }
}

impl AddArgs {
    fn is_empty_media(&self) -> bool {
        matches!(
            self.kind,
            Kind::Image | Kind::Video | Kind::Audio | Kind::File | Kind::Pdf
        ) && self.url.is_empty()
            && self.file.is_empty()
    }

    fn check_empty_media(&self) -> Result<()> {
        let given = [
            ("--name", self.name.is_some()),
            ("--width", self.width.is_some()),
        ];
        match given.into_iter().find(|(_, set)| *set) {
            Some((option, _)) => Err(Error::Validation(format!(
                "{option} needs --url LINK or --file LOCAL. `{}` without them adds an empty block, to fill in the app.",
                self.kind.name()
            ))),
            None => Ok(()),
        }
    }

    fn one_source(&self) -> Result<Source<'_>> {
        match (self.url.as_slice(), self.file.as_slice()) {
            ([url], []) => Ok(Source::Url(url)),
            ([], [file]) => Ok(Source::File(file)),
            _ => Err(Error::Validation(format!(
                "`{}` takes one --url LINK or one --file LOCAL, not more. Without them it adds an empty block.",
                self.kind.name()
            ))),
        }
    }

    fn code_text(&self) -> Result<Option<String>> {
        self.given_text("code")
    }

    fn given_text(&self, what: &str) -> Result<Option<String>> {
        match (self.file.as_slice(), self.text.as_deref()) {
            ([], None) => Ok(None),
            ([], Some("-")) => {
                if std::io::stdin().is_terminal() {
                    return Err(Error::Validation(format!(
                        "Nothing on standard input. Pipe the {what} in, or give TEXT or --file F."
                    )));
                }
                read_text_from(std::io::stdin()).map(Some)
            }
            ([], Some(text)) => Ok(Some(text.to_string())),
            ([file], None) => read_text_file(file).map(Some),
            _ => Err(Error::Validation(format!(
                "Give the {what} once: as TEXT, or with one --file F."
            ))),
        }
        .map(|text| text.map(|t| t.strip_suffix('\n').map(str::to_string).unwrap_or(t)))
    }

    fn column_count(&self) -> u32 {
        let texts = u32::try_from(self.column_text.len()).unwrap_or(u32::MAX);
        self.cols.unwrap_or(texts.max(2))
    }

    fn page_name(&self) -> Result<Option<&str>> {
        match (self.name.as_deref(), self.text.as_deref()) {
            (Some(_), Some(_)) => Err(Error::Validation(
                "Give the name once: as TEXT or with --name.".into(),
            )),
            (name, text) => Ok(name.or(text)),
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.check_options()?;
        let rich_text = !matches!(
            self.kind,
            Kind::Code | Kind::Mermaid | Kind::Math | Kind::Table
        );
        if let Some(text) = self.text.as_deref().filter(|_| rich_text) {
            parse_rich_text_checked(text).map_err(Error::Validation)?;
        }
        match self.kind {
            _ if self.is_empty_media() => self.check_empty_media()?,
            Kind::Image | Kind::Video | Kind::File => {
                match self.one_source()? {
                    Source::Url(url) => check_link(url)?,
                    Source::File(file) => check_file(file)?,
                };
            }
            Kind::Audio | Kind::Pdf => {
                let source = self.one_source()?;
                check_media_type(self.kind, &source)?;
                match source {
                    Source::Url(url) => check_link(url)?,
                    Source::File(file) => check_file(file)?,
                };
            }
            Kind::Bookmark | Kind::Embed => match self.url.as_slice() {
                [url] => {
                    web_address_with_scheme(url)?;
                }
                _ => {
                    return Err(Error::Validation(format!(
                        "`{}` needs one --url LINK.",
                        self.kind.name()
                    )))
                }
            },
            Kind::Gallery => {
                if self.url.is_empty() && self.file.is_empty() {
                    return Err(Error::Validation(
                        "`gallery` needs at least one image: --url LINK or --file LOCAL, as many as you like.".into(),
                    ));
                }
                self.url.iter().try_for_each(|u| check_link(u))?;
                self.file.iter().try_for_each(|f| check_file(f))?;
            }
            Kind::Callout => {
                if let Some(icon) = self.icon.as_deref() {
                    CalloutIcon::read(icon, self.color)?;
                }
            }
            Kind::Math => {
                if self.formula.is_some() && self.text.is_some() {
                    return Err(Error::Validation(
                        "Give the formula once: as TEXT or with --formula.".into(),
                    ));
                }
            }
            Kind::InlineMath => {
                if self.formula.as_deref().unwrap_or("").is_empty() {
                    return Err(Error::Validation(
                        "`inline-math` needs --formula, for example --formula 'E = mc^2'.".into(),
                    ));
                }
            }
            Kind::Columns => {
                let count = self.column_count();
                if !(2..=MAX_COLUMNS).contains(&count) {
                    let instead = if count > MAX_COLUMNS {
                        "For more side by side, use `appf doc add <PATH> table --rows 1 --cols N`."
                    } else {
                        "For a single column, use `appf doc add <PATH> text`."
                    };
                    return Err(Error::Validation(format!(
                        "`columns` takes --count 2 to {MAX_COLUMNS} (the same as --cols). {instead}"
                    )));
                }
                if self.column_text.len() > count as usize {
                    return Err(Error::Validation(format!(
                        "There are {} --text for {count} columns. Give --text once per column at most.",
                        self.column_text.len()
                    )));
                }
                for text in &self.column_text {
                    markdown_specs(text)?;
                }
            }
            Kind::Table => {
                let filled = self.text.is_some() || !self.file.is_empty();
                if filled && (self.rows.is_some() || self.cols.is_some()) {
                    return Err(Error::Validation(
                        "Give the table once: a Markdown table (TEXT, --file F, or `-` for standard input), or --rows and --cols for an empty one.".into(),
                    ));
                }
                if self.file.len() > 1 || (self.text.is_some() && !self.file.is_empty()) {
                    return Err(Error::Validation(
                        "Give the table once: as TEXT, or with one --file F.".into(),
                    ));
                }
                let (rows, cols) = (self.rows.unwrap_or(2), self.cols.unwrap_or(2));
                if !(1..=100).contains(&rows) || !(1..=50).contains(&cols) {
                    let instead = if rows > 100 || cols > 50 {
                        " For a larger table, make several, or write it as a Markdown table and add it with `appf doc append <PATH>`."
                    } else {
                        ""
                    };
                    return Err(Error::Validation(format!(
                        "`table` takes --rows 1 to 100 and --cols 1 to 50.{instead}"
                    )));
                }
                if let Some(text) = self.text.as_deref().filter(|text| *text != "-") {
                    table_from_markdown(text)?;
                }
            }
            Kind::PageLink => {
                if self.page.is_none() {
                    return Err(Error::Validation(
                        "`page-link` needs --page PATH: the page to link to.".into(),
                    ));
                }
            }
            Kind::Date => {
                let (_, include_time) = date_value(self.date.as_deref(), (1970, 1, 1))?;
                if let Some(name) = self.reminder.as_deref() {
                    if timed_reminder_without_time(name, include_time).map_err(Error::Validation)? {
                        return Err(Error::Validation(format!(
                            "The reminder {name} needs a time: give --date YYYY-MM-DDTHH:MM."
                        )));
                    }
                }
            }
            Kind::Code | Kind::Mermaid => {
                if self.file.len() > 1 || (self.text.is_some() && !self.file.is_empty()) {
                    return Err(Error::Validation(
                        "Give the code once: as TEXT, or with one --file F.".into(),
                    ));
                }
            }
            kind if kind == Kind::SubPage || kind.database().is_some() => {
                self.page_name()?;
                let linked = matches!(kind.database(), Some((_, true)));
                if linked && self.db.is_none() {
                    return Err(Error::Validation(format!(
                        "`{}` needs --db PATH: the database to show. `appf db list` lists them.",
                        self.kind.name()
                    )));
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Made {
    pub view_id: Option<String>,
    pub database_id: Option<String>,
    pub pages_to_trash: Vec<String>,
}

async fn create_view(
    ctx: &Ctx,
    ws: &str,
    parent: &str,
    layout: i64,
    name: Option<&str>,
) -> Result<Value> {
    let mut body = json!({"parent_view_id": parent, "layout": layout});
    if let (Some(name), Some(map)) = (name, body.as_object_mut()) {
        map.insert("name".into(), json!(name));
    }
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{ws}/page-view"),
        Some(body),
    )
    .await
}

async fn resolve_database(ctx: &Ctx, ws: &str, arg: &str) -> Result<SourceDatabase> {
    let source = find_database(ctx, ws, arg).await?;
    let page_name = match ctx.folder_tree(ws).await {
        Ok(tree) => database_page_name(&tree, &source.id),
        Err(_) => None,
    };
    Ok(SourceDatabase {
        name: page_name.unwrap_or(source.name),
        ..source
    })
}

fn database_page_name(tree: &Value, database_id: &str) -> Option<String> {
    let mut open = vec![tree];
    while let Some(view) = open.pop() {
        let extra = view.get("extra");
        let is_container = extra
            .and_then(|extra| extra.get("is_database_container"))
            .and_then(Value::as_bool)
            == Some(true);
        let database = extra
            .and_then(|extra| extra.get("database_id"))
            .and_then(Value::as_str);
        if is_container && database == Some(database_id) {
            return Some(str_field(view, "name", "").to_string());
        }
        open.extend(views_in(view, "children"));
    }
    None
}

async fn find_database(ctx: &Ctx, ws: &str, arg: &str) -> Result<SourceDatabase> {
    let list_path = format!("/api/workspace/{ws}/database");
    let (list, node) = tokio::join!(ctx.get(&list_path, &[]), ctx.resolve_path(ws, Some(arg)));
    let list = list?;
    let find = |token: &str| -> Option<SourceDatabase> {
        for db in list.as_array().into_iter().flatten() {
            let Some(id) = db.get("id").and_then(Value::as_str) else {
                continue;
            };
            let views = views_in(db, "views");
            let named = views.iter().find(|v| str_field(v, "view_id", "") == token);
            if named.is_none() && id != token {
                continue;
            }
            return Some(SourceDatabase {
                id: id.to_string(),
                name: named
                    .or(views.first())
                    .map_or("", |v| str_field(v, "name", ""))
                    .to_string(),
                view_id: view_to_copy(views, Some(token))
                    .or_else(|| view_to_copy(views, None))
                    .map(str::to_string),
                dashboard: named
                    .filter(|view| is_dashboard(view))
                    .map(|_| token.to_string()),
            });
        }
        None
    };
    let trimmed = arg.trim_matches('/');
    let node = match node {
        Ok(node) => node,
        Err(e) if is_uuid(trimmed) => return find(trimmed).ok_or(e),
        Err(e) => return Err(e),
    };
    let from_extra = || {
        let id = node.pointer("/extra/database_id").and_then(Value::as_str)?;
        Some(SourceDatabase {
            id: id.to_string(),
            name: String::new(),
            view_id: view_to_copy(views_in(&node, "children"), None).map(str::to_string),
            dashboard: None,
        })
    };
    let source = find(str_field(&node, "view_id", "")).or_else(from_extra);
    match source {
        Some(source) => Ok(SourceDatabase {
            name: str_field(&node, "name", "").to_string(),
            ..source
        }),
        None => Err(Error::Other(format!(
            "'{arg}' is not a database. `appf db list` lists the databases."
        ))),
    }
}

fn is_dashboard(view: &Value) -> bool {
    view.get("layout").and_then(Value::as_i64) == Some(Layout::Dashboard.number_in_folder())
}

fn views_in<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(crate) async fn resolve_mentions_in(
    mentions: &mut Mentions<'_>,
    spec: &mut BlockSpec,
) -> Result<()> {
    if let Some(text) = spec.text.as_mut() {
        mentions.resolve(text, None).await?;
    }
    for child in &mut spec.children {
        Box::pin(resolve_mentions_in(mentions, child)).await?;
    }
    Ok(())
}

async fn build(
    ctx: &Ctx,
    ws: &str,
    doc_id: &str,
    args: &AddArgs,
    made: &mut Made,
) -> Result<BlockSpec> {
    let text = args.text.as_deref().unwrap_or("");
    let spec = match args.kind {
        kind if args.is_empty_media() => empty_media_spec(kind),
        Kind::Callout => callout_spec(text, args.icon.as_deref(), args.color)?,
        Kind::Code => code_spec(
            &args.code_text()?.unwrap_or_default(),
            args.language.as_deref(),
        ),
        Kind::Mermaid => code_spec(
            &args
                .code_text()?
                .unwrap_or_else(|| MERMAID_SAMPLE.to_string()),
            Some("mermaid"),
        ),
        Kind::Divider => divider_spec(),
        Kind::Math => math_spec(args.formula.as_deref().unwrap_or(text)),
        Kind::File => {
            let source = args.one_source()?;
            let (url, uploaded) = match source {
                Source::Url(url) => (url.to_string(), false),
                Source::File(file) => (ops::upload(ctx, ws, doc_id, file).await?.0, true),
            };
            let name = args.name.clone().unwrap_or_else(|| ops::file_name(&source));
            file_spec(&url, &name, uploaded, ops::now_ms())
        }
        Kind::Audio | Kind::Pdf => {
            let source = args.one_source()?;
            let (url, uploaded) = match source {
                Source::Url(url) => (url.to_string(), false),
                Source::File(file) => (ops::upload(ctx, ws, doc_id, file).await?.0, true),
            };
            let name = args.name.clone().unwrap_or_else(|| ops::file_name(&source));
            if args.kind == Kind::Audio {
                audio_spec(&url, &name, uploaded, ops::now_ms())
            } else {
                pdf_spec(&url, &name, uploaded, ops::now_ms())
            }
        }
        Kind::Bookmark | Kind::Embed => {
            let url =
                web_address_with_scheme(args.url.first().map(String::as_str).unwrap_or_default())?;
            let preview = if args.kind == Kind::Embed {
                "embed"
            } else {
                "bookmark"
            };
            link_preview_spec(&url, preview)
        }
        Kind::Gallery => {
            let mut images: Vec<(String, bool)> =
                args.url.iter().map(|u| (u.clone(), false)).collect();
            for file in &args.file {
                let (url, _) = ops::upload(ctx, ws, doc_id, file).await?;
                images.push((url, true));
            }
            gallery_spec(&images)
        }
        Kind::Outline => outline_spec(),
        Kind::Columns => columns_with(args.column_count(), &args.column_text)?,
        Kind::Table => match args.given_text("table")? {
            Some(markdown) => table_from_markdown(&markdown)?,
            None => table_spec(args.rows.unwrap_or(2), args.cols.unwrap_or(2)),
        },
        Kind::SubPage => {
            let answer = create_view(ctx, ws, doc_id, 0, args.page_name()?).await?;
            let view_id = view_id_of(&answer, "page")?;
            let spec = sub_page_spec(&view_id);
            made.pages_to_trash.push(view_id.clone());
            made.view_id = Some(view_id);
            spec
        }
        Kind::PageLink => {
            let page = args.page.as_deref().unwrap_or_default();
            let page_id = ctx.resolve_view_id(ws, page).await?;
            page_link_spec(text, &page_id)
        }
        Kind::Date => {
            let (date, include_time) = date_value(args.date.as_deref(), local_today())?;
            let mut mention = json!({"type": "date", "date": date, "include_time": include_time});
            if let Some(name) = args.reminder.as_deref() {
                add_reminder(&mut mention, name).map_err(Error::Validation)?;
            }
            date_mention_spec(text, mention)
        }
        Kind::InlineMath => inline_math_spec(text, args.formula.as_deref().unwrap_or_default()),
        Kind::Image | Kind::Video => {
            return Err(Error::Other(
                "Images and videos go through `insert_media`.".into(),
            ))
        }
        kind if kind.database().is_some() => build_database(ctx, ws, doc_id, args, made).await?,
        kind => text_spec(kind, text, args.checked, args.icon.as_deref())
            .ok_or_else(|| Error::Other(format!("`{}` is not supported yet.", kind.name())))?,
    };
    Ok(spec)
}

async fn build_database(
    ctx: &Ctx,
    ws: &str,
    doc_id: &str,
    args: &AddArgs,
    made: &mut Made,
) -> Result<BlockSpec> {
    let Some((layout, linked)) = args.kind.database() else {
        return Err(Error::Other(format!(
            "`{}` is not a database kind.",
            args.kind.name()
        )));
    };
    let name = args.page_name()?;
    if linked {
        let source = resolve_database(ctx, ws, args.db.as_deref().unwrap_or_default()).await?;
        let name = name
            .map(str::to_string)
            .unwrap_or_else(|| format!("View of {}", source.name).trim_end().to_string());
        if layout.uses_older_request() {
            let body = json!({
                "parent_view_id": doc_id,
                "database_id": source.id,
                "layout": layout.number_in_folder(),
                "name": name,
                "embedded": true,
            });
            let view = add_database_view(ctx, ws, doc_id, body)
                .await
                .map_err(|error| database::not_created(&error, None))?;
            made.pages_to_trash.push(view.clone());
            made.view_id = Some(view);
            made.database_id = Some(source.id);
        } else {
            database::create_linked_view(ctx, ws, doc_id, layout, &name, &source, made).await?;
        }
    } else if layout.uses_older_request() {
        let answer = create_view(ctx, ws, doc_id, layout.number_in_folder(), name).await?;
        made.database_id = answer
            .get("database_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        made.view_id = Some(view_id_of(&answer, "database")?);
    } else if layout == Layout::Dashboard {
        database::create_dashboard(ctx, ws, doc_id, name, made).await?;
    } else {
        database::create_database(ctx, ws, doc_id, layout, name, made).await?;
    }
    Ok(database_spec(
        layout.word(),
        doc_id,
        made.view_id.as_deref().unwrap_or_default(),
        made.database_id.as_deref(),
    ))
}

fn how_to_remove(made: &Made) -> String {
    if made.pages_to_trash.is_empty() {
        return "It is inside a new database under this page: find that database with `appf ls <PATH>` and remove it with `appf page trash`".into();
    }
    let commands: Vec<String> = made
        .pages_to_trash
        .iter()
        .map(|page| format!("`appf page trash {page}`"))
        .collect();
    format!("Remove it with {}", commands.join(" and "))
}

pub async fn add(ctx: &Ctx, args: &AddArgs) -> Result<Value> {
    args.validate()?;
    [&args.page, &args.db]
        .into_iter()
        .flatten()
        .try_for_each(|path| refuse_an_empty_path(path))?;
    if let (Kind::Callout, Some(icon)) = (args.kind, args.icon.as_deref()) {
        CalloutIcon::read(icon, args.color)?
            .check_listed(ctx)
            .await?;
    }
    if matches!(args.kind, Kind::Image | Kind::Video) && !args.is_empty_media() {
        let ty = if args.kind == Kind::Video {
            "video"
        } else {
            "image"
        };
        let options = ops::MediaOptions {
            name: args.name.as_deref(),
            index: args.index,
            width: args.width,
            keep_empty_start: args.keep_empty_start,
        };
        let mut out = ops::insert_media(ctx, &args.path, ty, args.one_source()?, options).await?;
        if let Some(map) = out.as_object_mut() {
            map.insert("kind".into(), json!(args.kind.name()));
        }
        return Ok(out);
    }
    let needs_tree_page = args.kind == Kind::SubPage || args.kind.database().is_some();
    if needs_tree_page && ops::row_id_of(&args.path)?.is_some() {
        return Err(Error::Validation(format!(
            "`{}` makes a page under the document, and a row's body cannot hold pages. Use a page path.",
            args.kind.name()
        )));
    }
    let open = ops::OpenDoc::for_new_blocks(ctx, &args.path).await?;
    let mut made = Made::default();
    let mut spec = build(ctx, &open.ws, &open.id, args, &mut made)
        .await
        .map_err(|e| {
            if made.pages_to_trash.is_empty() {
                return e;
            }
            Error::Other(format!(
                "The `{}` was created only in part, and its block was not added to the document: {e}. {}, then run this again.",
                args.kind.name(),
                how_to_remove(&made)
            ))
        })?;
    if args.collapsed {
        spec.data["collapsed"] = json!(true);
    }
    if args.smart_symbols {
        spec_with_typed_symbols(&mut spec);
    }
    let mut mentions = Mentions::new(ctx, &open.ws, Some(&open.id));
    resolve_mentions_in(&mut mentions, &mut spec).await?;
    let (block_id, at, blank) = insert_in_place_of_blank_start(
        &open.doc,
        &open.id,
        &spec,
        args.index,
        args.keep_empty_start,
    )?;
    let bytes = open.push(ctx).await.map_err(|e| match &made.view_id {
        Some(view) => Error::Other(format!(
            "The {} {view} was created, but its block was not added to the document: {e}. {}, then run this again.",
            if args.kind.database().is_some() { "view" } else { "page" },
            how_to_remove(&made)
        )),
        None => e,
    })?;
    ops::mark_row_body_filled(ctx, &open.ws, &args.path).await?;
    let mut out = json!({
        "view_id": open.id, "block_id": block_id, "type": spec.ty, "kind": args.kind.name(),
        "index": at, "data": spec.data, "update_bytes": bytes,
    });
    if ops::row_id_of(&args.path)?.is_none() {
        if let Some(warning) = mentions
            .tell_the_people_or_warn(Some(&block_id), args.notify)
            .await
        {
            out["warning"] = json!(warning);
        }
    }
    if let Some(map) = out.as_object_mut() {
        if let Some(blank) = blank {
            map.insert("replaced_empty_paragraph".into(), json!(blank));
        }
        if let Some(view) = made.view_id {
            map.insert("created_view_id".into(), json!(view));
        }
        if let Some(db) = made.database_id {
            map.insert("database_id".into(), json!(db));
        }
    }
    Ok(out)
}

pub async fn run(ctx: &Ctx, args: AddArgs) -> Result<()> {
    let out = add(ctx, &args).await?;
    if ctx.json {
        print_json(&out);
        return Ok(());
    }
    let text = |key: &str| match out.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => String::new(),
    };
    let mut line = format!(
        "Added {} block {} at index {}",
        text("type"),
        text("block_id"),
        text("index")
    );
    if args.is_empty_media() {
        line.push_str(", empty: pick its file in the app");
    } else if let Some(url) = out.pointer("/data/url").and_then(Value::as_str) {
        line.push_str(&format!(": {url}"));
    }
    if let Some(view) = out.get("created_view_id").and_then(Value::as_str) {
        let what = if args.kind.database().is_some() {
            "view"
        } else {
            "page"
        };
        line.push_str(&format!(" (new {what} {view})"));
    }
    if out.get("replaced_empty_paragraph").is_some() {
        line.push_str(" (in place of the page's empty first paragraph)");
    }
    println!("{}", term_safe_line(&line));
    Ok(())
}
