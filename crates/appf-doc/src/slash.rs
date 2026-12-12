//! `doc add`: put one block into a document, of the kind a "/" (slash) menu
//! item of the AppFlowy desktop and web apps makes. `SLASH.md` lists every
//! menu item, the block it makes and where this follows which app.
//!
//! The builders at the top are pure: they return a `BlockSpec` (type, data,
//! text, children). `insert_tree` writes a spec into the Yjs document, and
//! `add` does the network part around it.

use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use appf_core::collab_doc::COLLAB_TYPE_DOCUMENT;
use appf_core::collab_edit::{fetch_collab_doc, push_web_update};
use appf_core::delta::DeltaOp;
use appf_core::markdown::parse_rich_text;
use appf_core::ctx::is_uuid;
use appf_core::output::{print_json, str_field};
use appf_core::{Ctx, Error, Method, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Map as JsonMap, Value};
use yrs::types::text::TextPrelim;
use yrs::types::{Attrs, Delta};
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, Text,
    Transact, TransactionMut,
};

use crate::edit;
use crate::ops::{self, Source};

/// The character the desktop app puts under a mention or an inline formula.
pub const INLINE_CHAR: &str = "$";

/// The diagram the web app puts into a new Mermaid block.
pub const MERMAID_SAMPLE: &str = "graph TD\n  Mermaid --> Diagram";

/// The emoji the desktop app gives a new callout.
pub const CALLOUT_ICON: &str = "📌";

/// The slash-menu items `doc add` can make.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Kind {
    /// Plain paragraph.
    #[value(alias = "paragraph")]
    Text,
    /// Heading 1.
    #[value(alias = "h1")]
    Heading1,
    /// Heading 2.
    #[value(alias = "h2")]
    Heading2,
    /// Heading 3.
    #[value(alias = "h3")]
    Heading3,
    /// Bulleted list item.
    #[value(alias = "bullet")]
    BulletedList,
    /// Numbered list item.
    #[value(alias = "numbered")]
    NumberedList,
    /// To-do list item. --checked ticks it.
    #[value(alias = "todo-list", alias = "to-do")]
    Todo,
    /// Toggle list: a line that folds what is under it.
    #[value(alias = "toggle")]
    ToggleList,
    /// Toggle heading 1.
    ToggleHeading1,
    /// Toggle heading 2.
    ToggleHeading2,
    /// Toggle heading 3.
    ToggleHeading3,
    /// Quote.
    Quote,
    /// Callout. --icon sets the emoji.
    Callout,
    /// Code block. Code from TEXT, --file or standard input; --language names the language.
    Code,
    /// Mermaid diagram (a code block with the language `mermaid`; web app only).
    Mermaid,
    /// Divider line.
    Divider,
    /// Math equation block. Formula from --formula or TEXT.
    #[value(alias = "math-equation", alias = "equation")]
    Math,
    /// Image, from --url or --file (the same as `doc image`).
    Image,
    /// Video, from --url or --file (the same as `doc video`).
    Video,
    /// File attachment, from --url or --file.
    File,
    /// Link preview card for --url (the web app calls it Bookmark).
    #[value(alias = "link-preview")]
    Bookmark,
    /// Embedded link for --url.
    Embed,
    /// Photo gallery, from one or more --url and --file.
    #[value(alias = "photo-gallery", alias = "multi-image")]
    Gallery,
    /// Outline: the table of contents of the page.
    Outline,
    /// 2, 3 or 4 columns side by side (--cols), each with one empty paragraph.
    Columns,
    /// Table of --rows by --cols empty cells.
    #[value(alias = "simple-table")]
    Table,
    /// New page under this page, and the block that shows it. TEXT is its name.
    #[value(alias = "subpage")]
    SubPage,
    /// Paragraph with a link to the page --page (the apps' "Link to page").
    #[value(alias = "link-to-page", alias = "linked-doc")]
    PageLink,
    /// Paragraph with a date (--date, default today).
    Date,
    /// Paragraph with an inline formula (--formula).
    InlineMath,
    /// New grid database inside the page.
    Grid,
    /// New board (Kanban) database inside the page.
    #[value(alias = "kanban")]
    Board,
    /// New calendar database inside the page.
    Calendar,
    /// Grid view of the database --db, shown inside the page.
    LinkedGrid,
    /// Board view of the database --db, shown inside the page.
    #[value(alias = "linked-kanban")]
    LinkedBoard,
    /// Calendar view of the database --db, shown inside the page.
    LinkedCalendar,
}

impl Kind {
    /// The name people type on the command line.
    pub fn name(self) -> String {
        self.to_possible_value()
            .map(|v| v.get_name().to_string())
            .unwrap_or_default()
    }

    /// The arguments this kind takes.
    fn options(self) -> &'static [&'static str] {
        use Kind::*;
        match self {
            Text | Heading1 | Heading2 | Heading3 | BulletedList | NumberedList | ToggleList
            | ToggleHeading1 | ToggleHeading2 | ToggleHeading3 | Quote => &["TEXT"],
            Todo => &["TEXT", "--checked"],
            Callout => &["TEXT", "--icon"],
            Code => &["TEXT", "--language", "--file"],
            Mermaid => &["TEXT", "--file"],
            Divider | Outline => &[],
            Math => &["TEXT", "--formula"],
            Image | Gallery => &["--url", "--file"],
            Video | File => &["--url", "--file", "--name"],
            Bookmark | Embed => &["--url"],
            Columns => &["--cols"],
            Table => &["--rows", "--cols"],
            SubPage | Grid | Board | Calendar => &["TEXT", "--name"],
            PageLink => &["TEXT", "--page"],
            Date => &["TEXT", "--date"],
            InlineMath => &["TEXT", "--formula"],
            LinkedGrid | LinkedBoard | LinkedCalendar => &["TEXT", "--name", "--db"],
        }
    }

    /// (block type, server layout number) of a database kind.
    fn database(self) -> Option<(&'static str, i64, bool)> {
        match self {
            Kind::Grid => Some(("grid", 1, false)),
            Kind::Board => Some(("board", 2, false)),
            Kind::Calendar => Some(("calendar", 3, false)),
            Kind::LinkedGrid => Some(("grid", 1, true)),
            Kind::LinkedBoard => Some(("board", 2, true)),
            Kind::LinkedCalendar => Some(("calendar", 3, true)),
            _ => None,
        }
    }
}

/// The arguments of `doc add`.
#[derive(Debug, Clone, Args)]
pub struct AddArgs {
    /// Space/Page path or document id.
    pub path: String,
    /// The slash-menu item to add.
    #[arg(value_enum)]
    pub kind: Kind,
    /// The text of the block; Markdown marks such as **bold** work. For `code`, `-` reads standard input.
    pub text: Option<String>,
    /// Top-level position, 0 is the top. Default: the end.
    #[arg(long, value_name = "N")]
    pub index: Option<u32>,
    /// todo: start with the box ticked.
    #[arg(long)]
    pub checked: bool,
    /// callout: the emoji in front. Default: the pin the desktop app uses.
    #[arg(long, value_name = "EMOJI")]
    pub icon: Option<String>,
    /// code: the language, for example rust.
    #[arg(long, value_name = "LANG")]
    pub language: Option<String>,
    /// file, image, video, gallery: a local file to upload. code, mermaid: read the text from this file.
    #[arg(long, value_name = "LOCAL")]
    pub file: Vec<PathBuf>,
    /// file, image, video, bookmark, embed, gallery: a link on the web.
    #[arg(long)]
    pub url: Vec<String>,
    /// math, inline-math: the formula in LaTeX.
    #[arg(long)]
    pub formula: Option<String>,
    /// file, video: the name shown. sub-page and databases: the name of the new page.
    #[arg(long)]
    pub name: Option<String>,
    /// table: number of rows. Default 2.
    #[arg(long, value_name = "R")]
    pub rows: Option<u32>,
    /// table: number of columns, default 2. columns: 2, 3 or 4, default 2.
    #[arg(long, value_name = "C")]
    pub cols: Option<u32>,
    /// page-link: Space/Page path or view id of the page to link to.
    #[arg(long, value_name = "PATH")]
    pub page: Option<String>,
    /// date: YYYY-MM-DD, or YYYY-MM-DDTHH:MM to show a time too. Default: today.
    #[arg(long)]
    pub date: Option<String>,
    /// linked-grid, linked-board, linked-calendar: path or view id of the database to show.
    #[arg(long, value_name = "PATH")]
    pub db: Option<String>,
}

impl AddArgs {
    /// Arguments with every option unset.
    pub fn new(path: impl Into<String>, kind: Kind) -> Self {
        Self {
            path: path.into(),
            kind,
            text: None,
            index: None,
            checked: false,
            icon: None,
            language: None,
            file: Vec::new(),
            url: Vec::new(),
            formula: None,
            name: None,
            rows: None,
            cols: None,
            page: None,
            date: None,
            db: None,
        }
    }

    /// An error when an option was given that this kind does not take.
    pub fn check_options(&self) -> Result<()> {
        let given = [
            ("TEXT", self.text.is_some()),
            ("--checked", self.checked),
            ("--icon", self.icon.is_some()),
            ("--language", self.language.is_some()),
            ("--file", !self.file.is_empty()),
            ("--url", !self.url.is_empty()),
            ("--formula", self.formula.is_some()),
            ("--name", self.name.is_some()),
            ("--rows", self.rows.is_some()),
            ("--cols", self.cols.is_some()),
            ("--page", self.page.is_some()),
            ("--date", self.date.is_some()),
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

// ---------------------------------------------------------------------------
// Block specs (pure)
// ---------------------------------------------------------------------------

/// One block to write: its type, its data, its text and the blocks inside.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockSpec {
    pub ty: String,
    pub data: Value,
    /// The rich text. `None` for a block that holds no text (divider, table,
    /// media): the apps give those no entry in the text map.
    pub text: Option<Vec<DeltaOp>>,
    pub children: Vec<BlockSpec>,
}

impl BlockSpec {
    /// A block with no text and no children.
    pub fn bare(ty: &str, data: Value) -> Self {
        Self {
            ty: ty.to_string(),
            data,
            text: None,
            children: Vec::new(),
        }
    }

    /// A block with text.
    pub fn with_text(ty: &str, data: Value, text: Vec<DeltaOp>) -> Self {
        Self {
            ty: ty.to_string(),
            data,
            text: Some(text),
            children: Vec::new(),
        }
    }

    /// A block with no text that holds other blocks.
    pub fn container(ty: &str, data: Value, children: Vec<BlockSpec>) -> Self {
        Self {
            ty: ty.to_string(),
            data,
            text: None,
            children,
        }
    }
}

/// TEXT as rich text: Markdown inline marks become attributes.
pub fn rich(text: &str) -> Vec<DeltaOp> {
    if text.is_empty() {
        return Vec::new();
    }
    parse_rich_text(text)
        .into_iter()
        .filter(|op| !op.insert.is_empty())
        .collect()
}

/// The blocks that are a line of text: paragraph, headings, list items,
/// toggles, quote, callout. `None` for every other kind.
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

/// A code block. The text goes in as it is, with no Markdown reading.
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

/// A file block. `uploaded` tells a file in AppFlowy's storage (url_type 2)
/// from a link elsewhere (url_type 1).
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

/// A link preview. `preview_type` is "bookmark" (the card the web app's
/// Bookmark item makes) or "embed" (the desktop app's embed).
pub fn link_preview_spec(url: &str, preview_type: &str) -> BlockSpec {
    BlockSpec::bare("link_preview", json!({"url": url, "preview_type": preview_type}))
}

/// A photo gallery. Each image is (url, uploaded).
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

/// `n` columns of the same width, each with one empty paragraph.
pub fn columns_spec(n: u32) -> BlockSpec {
    let ratio = 1.0 / f64::from(n.max(1));
    let columns = (0..n)
        .map(|_| BlockSpec::container("simple_column", json!({"ratio": ratio}), vec![empty_paragraph()]))
        .collect();
    BlockSpec::container("simple_columns", json!({}), columns)
}

/// A table of empty cells: rows hold cells, each cell holds one paragraph.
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

/// A database shown inside the page. `ty` is grid, board or calendar;
/// `parent_id` is the view the database view hangs under.
pub fn database_spec(ty: &str, parent_id: &str, view_id: &str, database_id: Option<&str>) -> BlockSpec {
    let mut data = json!({"parent_id": parent_id, "view_id": view_id});
    if let (Some(db), Some(map)) = (database_id, data.as_object_mut()) {
        // The web app also writes these two; the desktop app ignores them.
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

/// A paragraph: `before` as rich text, then one inline item.
fn inline_spec(before: &str, item: DeltaOp) -> BlockSpec {
    let mut ops = rich(before);
    ops.push(item);
    BlockSpec::with_text("paragraph", json!({}), ops)
}

/// A paragraph that ends in a link to a page (a mention of type `page`).
pub fn page_link_spec(before: &str, page_id: &str) -> BlockSpec {
    inline_spec(
        before,
        inline_op(json!({"mention": {"type": "page", "page_id": page_id}})),
    )
}

/// A paragraph that ends in a date (a mention of type `date`).
pub fn date_spec(before: &str, date: &str, include_time: bool) -> BlockSpec {
    inline_spec(
        before,
        inline_op(json!({"mention": {"type": "date", "date": date, "include_time": include_time}})),
    )
}

/// A paragraph that ends in an inline formula.
pub fn inline_math_spec(before: &str, formula: &str) -> BlockSpec {
    inline_spec(before, inline_op(json!({"formula": formula})))
}

/// The (year, month, day) of a Unix time, in UTC.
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

fn number(text: &str, len: usize, min: u32, max: u32) -> Option<u32> {
    if text.len() != len || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| (min..=max).contains(n))
}

/// The stored date string and whether it shows a time. `input` is
/// `YYYY-MM-DD`, or that plus `THH:MM` or `THH:MM:SS` (a space works in
/// place of the T, a final Z is kept). `None` means `today`, as (year,
/// month, day).
pub fn date_value(input: Option<&str>, today: (i64, i64, i64)) -> Result<(String, bool)> {
    let Some(input) = input.map(str::trim) else {
        let (y, m, d) = today;
        return Ok((format!("{y:04}-{m:02}-{d:02}T00:00:00.000"), false));
    };
    let bad = || {
        Error::Validation(format!(
            "'{input}' is not a date. Write YYYY-MM-DD, or YYYY-MM-DDTHH:MM to show a time too."
        ))
    };
    let (date, time) = match input.split_once(['T', ' ']) {
        Some((date, time)) => (date, Some(time)),
        None => (input, None),
    };
    let mut parts = date.split('-');
    let (year, month, day) = (parts.next(), parts.next(), parts.next());
    let valid = parts.next().is_none()
        && year.and_then(|y| number(y, 4, 0, 9999)).is_some()
        && month.and_then(|m| number(m, 2, 1, 12)).is_some()
        && day.and_then(|d| number(d, 2, 1, 31)).is_some();
    if !valid {
        return Err(bad());
    }
    let Some(time) = time else {
        return Ok((format!("{date}T00:00:00.000"), false));
    };
    let (time, zone) = match time.strip_suffix('Z') {
        Some(rest) => (rest, "Z"),
        None => (time, ""),
    };
    let fields: Vec<&str> = time.split(':').collect();
    let (hour, minute, second) = match fields.as_slice() {
        [h, m] => (*h, *m, "00"),
        [h, m, s] => (*h, *m, *s),
        _ => return Err(bad()),
    };
    if number(hour, 2, 0, 23).is_none() || number(minute, 2, 0, 59).is_none() || number(second, 2, 0, 59).is_none() {
        return Err(bad());
    }
    Ok((format!("{date}T{hour}:{minute}:{second}.000{zone}"), true))
}

// ---------------------------------------------------------------------------
// Writing a spec into the Yjs document
// ---------------------------------------------------------------------------

struct Parts {
    page_id: String,
    blocks: MapRef,
    meta: MapRef,
    children_map: MapRef,
    text_map: Option<MapRef>,
    /// The page block's child list.
    root: ArrayRef,
}

fn ymap(out: Option<Out>, what: &str) -> Result<MapRef> {
    match out {
        Some(Out::YMap(map)) => Ok(map),
        _ => Err(Error::Other(format!(
            "The document has no {what} map. Is this a document page?"
        ))),
    }
}

fn map_str(map: &MapRef, txn: &impl ReadTxn, key: &str) -> Option<String> {
    match map.get(txn, key) {
        Some(Out::Any(Any::String(s))) => Some(s.to_string()),
        _ => None,
    }
}

// The same lookup as `edit::parts`, which is private to that file.
fn parts(doc: &Doc) -> Result<Parts> {
    // Resolve the root before opening a transaction (yrs takes the store
    // lock when the root is missing).
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let document = ymap(data.get(&txn, "document"), "data/document")?;
    let page_id = map_str(&document, &txn, "page_id")
        .ok_or_else(|| Error::Other("The document has no page_id.".into()))?;
    let blocks = ymap(document.get(&txn, "blocks"), "blocks")?;
    let meta = ymap(document.get(&txn, "meta"), "meta")?;
    let children_map = ymap(meta.get(&txn, "children_map"), "meta/children_map")?;
    let text_map = match meta.get(&txn, "text_map") {
        Some(Out::YMap(map)) => Some(map),
        _ => None,
    };
    let page = ymap(blocks.get(&txn, &page_id), "page block")?;
    let root_key = map_str(&page, &txn, "children").unwrap_or_else(|| page_id.clone());
    let root = match children_map.get(&txn, &root_key) {
        Some(Out::YArray(array)) => array,
        _ => {
            return Err(Error::Other(format!(
                "The page block's child list {root_key} is missing."
            )))
        }
    };
    Ok(Parts {
        page_id,
        blocks,
        meta,
        children_map,
        text_map,
        root,
    })
}

// The same conversion as the core's private `collab_doc::json_to_any`.
fn json_to_any(value: &Value) -> Result<Any> {
    Ok(match value {
        Value::Null => Any::Null,
        Value::Bool(b) => Any::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Any::from(i),
            None if n.is_u64() => {
                return Err(Error::Other(format!("The number {n} is too large for the document.")))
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

/// The whole text goes in through one `apply_delta` call, as the core does
/// it: mixed single inserts leave formatting open over the next chunk.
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
    /// Write `spec` and everything inside it; returns the new block's id.
    /// Ids, the child-list key and the text key follow the web app's
    /// `createBlock`: all three are the block id.
    fn write(&self, txn: &mut TransactionMut, spec: &BlockSpec, parent: &str) -> Result<String> {
        let id = edit::new_block_id();
        let data = serde_json::to_string(&spec.data)?;
        let delta = spec.text.as_deref().map(delta_of).transpose()?;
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
        self.blocks.insert(txn, id.as_str(), MapPrelim::from_iter(fields));
        self.children_map.insert(txn, id.as_str(), ArrayPrelim::from(child_ids));
        if let Some(delta) = delta {
            let text = self.text_map.insert(txn, id.as_str(), TextPrelim::new(""));
            if !delta.is_empty() {
                text.apply_delta(txn, delta);
            }
        }
        Ok(id)
    }
}

/// Add `spec` to the page's top level at `index` (the end when `None` or
/// past the end). Returns the new block id and the index it landed at.
///
/// A block with no text and no children goes through
/// `edit::insert_media_block`, the same code `doc video` uses. That function
/// cannot write text or children, so those are written here.
pub fn insert_tree(doc: &Doc, spec: &BlockSpec, index: Option<u32>) -> Result<(String, u32)> {
    if spec.text.is_none() && spec.children.is_empty() {
        return edit::insert_media_block(doc, &spec.ty, &spec.data, index);
    }
    let p = parts(doc)?;
    let mut txn = doc.transact_mut();
    let text_map = match &p.text_map {
        Some(map) => map.clone(),
        None => p
            .meta
            .insert(&mut txn, "text_map", MapPrelim::from_iter(Vec::<(&str, In)>::new())),
    };
    let writer = Writer {
        blocks: &p.blocks,
        children_map: &p.children_map,
        text_map: &text_map,
    };
    let id = writer.write(&mut txn, spec, &p.page_id)?;
    let len = p.root.len(&txn);
    let at = index.map_or(len, |i| i.min(len));
    p.root.insert(&mut txn, at, In::from(id.as_str()));
    txn.commit();
    Ok((id, at))
}

// ---------------------------------------------------------------------------
// The command
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Today's date in the time zone of this computer, as (year, month, day).
fn local_today() -> (i64, i64, i64) {
    let secs = now_ms() / 1000;
    #[cfg(unix)]
    {
        let time = secs as libc::time_t;
        // SAFETY: `tm` is plain data, valid when zeroed; `localtime_r` only
        // writes into it and reads `time`, and both live through the call.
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

fn not_a_doc(id: &str, e: Error) -> Error {
    match e.status() {
        Some(404) => Error::Other(format!(
            "No document with id {id}. Check the path with `appf ls`, or that it is a page and not a database. ({e})"
        )),
        _ => e,
    }
}

fn check_link(url: &str) -> Result<()> {
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(())
    } else {
        Err(Error::Validation(format!(
            "'{url}' is not an http(s) link. Use --file for a local file."
        )))
    }
}

fn check_file(file: &Path) -> Result<()> {
    if file.is_file() {
        Ok(())
    } else {
        Err(Error::Validation(format!("No file at {}.", file.display())))
    }
}

/// The last part of a link or of a file path.
fn last_part(text: &str) -> String {
    text.split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string()
}

impl AddArgs {
    /// Exactly one of --url and --file, given once.
    fn one_source(&self) -> Result<Source<'_>> {
        match (self.url.as_slice(), self.file.as_slice()) {
            ([url], []) => Ok(Source::Url(url)),
            ([], [file]) => Ok(Source::File(file)),
            _ => Err(Error::Validation(format!(
                "`{}` needs exactly one of --url LINK and --file LOCAL.",
                self.kind.name()
            ))),
        }
    }

    /// The text of a code block: --file, TEXT, or standard input for `-`.
    fn code_text(&self) -> Result<Option<String>> {
        match (self.file.as_slice(), self.text.as_deref()) {
            ([], None) => Ok(None),
            ([], Some("-")) => {
                if std::io::stdin().is_terminal() {
                    return Err(Error::Validation(
                        "Nothing on standard input. Pipe the code in, or give TEXT or --file F.".into(),
                    ));
                }
                Ok(Some(std::io::read_to_string(std::io::stdin())?))
            }
            ([], Some(text)) => Ok(Some(text.to_string())),
            ([file], None) => std::fs::read_to_string(file)
                .map(Some)
                .map_err(|e| Error::Other(format!("Cannot read {}: {e}", file.display()))),
            _ => Err(Error::Validation(
                "Give the code once: as TEXT, or with one --file F.".into(),
            )),
        }
        // A final line break would show as an empty last line in the block.
        .map(|text| text.map(|t| t.strip_suffix('\n').map(str::to_string).unwrap_or(t)))
    }

    /// The name of a new page: --name, else TEXT.
    fn page_name(&self) -> Result<Option<&str>> {
        match (self.name.as_deref(), self.text.as_deref()) {
            (Some(_), Some(_)) => Err(Error::Validation(
                "Give the name once: as TEXT or with --name.".into(),
            )),
            (name, text) => Ok(name.or(text)),
        }
    }

    /// Checks that need no network, so a wrong command changes nothing.
    pub fn validate(&self) -> Result<()> {
        self.check_options()?;
        match self.kind {
            Kind::Image | Kind::Video | Kind::File => {
                match self.one_source()? {
                    Source::Url(url) => check_link(url)?,
                    Source::File(file) => check_file(file)?,
                };
            }
            Kind::Bookmark | Kind::Embed => match self.url.as_slice() {
                [url] => check_link(url)?,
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
                if !(2..=4).contains(&self.cols.unwrap_or(2)) {
                    return Err(Error::Validation(
                        "`columns` takes --cols 2, 3 or 4, as the apps' menu does.".into(),
                    ));
                }
            }
            Kind::Table => {
                let (rows, cols) = (self.rows.unwrap_or(2), self.cols.unwrap_or(2));
                if !(1..=100).contains(&rows) || !(1..=50).contains(&cols) {
                    return Err(Error::Validation(
                        "`table` takes --rows 1 to 100 and --cols 1 to 50.".into(),
                    ));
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
                date_value(self.date.as_deref(), (1970, 1, 1))?;
            }
            Kind::Code | Kind::Mermaid => {
                if self.file.len() > 1 || (self.text.is_some() && !self.file.is_empty()) {
                    return Err(Error::Validation(
                        "Give the code once: as TEXT, or with one --file F.".into(),
                    ));
                }
            }
            Kind::SubPage | Kind::Grid | Kind::Board | Kind::Calendar => {
                self.page_name()?;
            }
            Kind::LinkedGrid | Kind::LinkedBoard | Kind::LinkedCalendar => {
                self.page_name()?;
                if self.db.is_none() {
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

/// What `build` made besides the block.
#[derive(Default)]
struct Made {
    /// The view id of a page or database view created for the block.
    view_id: Option<String>,
    database_id: Option<String>,
}

async fn create_view(ctx: &Ctx, ws: &str, parent: &str, layout: i64, name: Option<&str>) -> Result<Value> {
    let mut body = json!({"parent_view_id": parent, "layout": layout});
    if let (Some(name), Some(map)) = (name, body.as_object_mut()) {
        map.insert("name".into(), json!(name));
    }
    ctx.send(Method::POST, &format!("/api/workspace/{ws}/page-view"), Some(body))
        .await
}

fn view_id_of(answer: &Value, what: &str) -> Result<String> {
    match answer.get("view_id").and_then(Value::as_str) {
        Some(id) if !id.is_empty() => Ok(id.to_string()),
        _ => Err(Error::Other(format!(
            "The server's answer for the new {what} has no view_id. Nothing was added to the document."
        ))),
    }
}

/// The database `arg` names, and a name for it: `arg` is the path or view
/// id of a database page or of one of its views, or a database id.
async fn resolve_database(ctx: &Ctx, ws: &str, arg: &str) -> Result<(String, String)> {
    let list = ctx.get(&format!("/api/workspace/{ws}/database"), &[]).await?;
    // (database id, view name) of the database with this id or this view.
    let find = |token: &str| -> Option<(String, String)> {
        for db in list.as_array().into_iter().flatten() {
            let Some(id) = db.get("id").and_then(Value::as_str) else {
                continue;
            };
            let views = db.get("views").and_then(Value::as_array);
            let mut names = views
                .into_iter()
                .flatten()
                .map(|v| (str_field(v, "view_id", ""), str_field(v, "name", "")));
            if id == token {
                let first = names.next().map(|(_, name)| name).unwrap_or_default();
                return Some((id.to_string(), first.to_string()));
            }
            if let Some((_, name)) = names.find(|(view, _)| *view == token) {
                return Some((id.to_string(), name.to_string()));
            }
        }
        None
    };
    let trimmed = arg.trim_matches('/');
    let node = match ctx.resolve_path(ws, Some(arg)).await {
        Ok(node) => node,
        // An id that is not in the page tree may still be a database id.
        Err(e) if is_uuid(trimmed) => return find(trimmed).ok_or(e),
        Err(e) => return Err(e),
    };
    // A database page made by the server is not in that list; it names its
    // database in `extra`.
    let from_extra = node
        .pointer("/extra/database_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let id = find(str_field(&node, "view_id", ""))
        .map(|(id, _)| id)
        .or(from_extra);
    match id {
        Some(id) => Ok((id, str_field(&node, "name", "").to_string())),
        None => Err(Error::Other(format!(
            "'{arg}' is not a database. `appf db list` lists the databases."
        ))),
    }
}

/// The block for `args`, after the uploads and page creations it needs.
async fn build(ctx: &Ctx, ws: &str, doc_id: &str, args: &AddArgs) -> Result<(BlockSpec, Made)> {
    let text = args.text.as_deref().unwrap_or("");
    let mut made = Made::default();
    let spec = match args.kind {
        Kind::Code => code_spec(&args.code_text()?.unwrap_or_default(), args.language.as_deref()),
        Kind::Mermaid => code_spec(
            &args.code_text()?.unwrap_or_else(|| MERMAID_SAMPLE.to_string()),
            Some("mermaid"),
        ),
        Kind::Divider => divider_spec(),
        Kind::Math => math_spec(args.formula.as_deref().unwrap_or(text)),
        Kind::File => {
            let source = args.one_source()?;
            let (url, uploaded, fallback) = match source {
                Source::Url(url) => (url.to_string(), false, last_part(url)),
                Source::File(file) => {
                    let (url, _) = ops::upload(ctx, ws, doc_id, file).await?;
                    let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
                    (url, true, name.unwrap_or_default())
                }
            };
            let name = args.name.clone().unwrap_or(fallback);
            file_spec(&url, &name, uploaded, now_ms())
        }
        Kind::Bookmark | Kind::Embed => {
            let url = args.url.first().map(String::as_str).unwrap_or_default();
            let preview = if args.kind == Kind::Embed { "embed" } else { "bookmark" };
            link_preview_spec(url, preview)
        }
        Kind::Gallery => {
            let mut images: Vec<(String, bool)> = args.url.iter().map(|u| (u.clone(), false)).collect();
            for file in &args.file {
                let (url, _) = ops::upload(ctx, ws, doc_id, file).await?;
                images.push((url, true));
            }
            gallery_spec(&images)
        }
        Kind::Outline => outline_spec(),
        Kind::Columns => columns_spec(args.cols.unwrap_or(2)),
        Kind::Table => table_spec(args.rows.unwrap_or(2), args.cols.unwrap_or(2)),
        Kind::SubPage => {
            let answer = create_view(ctx, ws, doc_id, 0, args.page_name()?).await?;
            let view_id = view_id_of(&answer, "page")?;
            let spec = sub_page_spec(&view_id);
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
            date_spec(text, &date, include_time)
        }
        Kind::InlineMath => inline_math_spec(text, args.formula.as_deref().unwrap_or_default()),
        Kind::Grid | Kind::Board | Kind::Calendar | Kind::LinkedGrid | Kind::LinkedBoard | Kind::LinkedCalendar => {
            build_database(ctx, ws, doc_id, args, &mut made).await?
        }
        Kind::Image | Kind::Video => {
            return Err(Error::Other("Images and videos go through `insert_media`.".into()))
        }
        kind => text_spec(kind, text, args.checked, args.icon.as_deref())
            .ok_or_else(|| Error::Other(format!("`{}` is not supported yet.", kind.name())))?,
    };
    Ok((spec, made))
}

/// A new database under the page, or a new view of an existing database
/// (`--db`), and the block that shows it.
async fn build_database(ctx: &Ctx, ws: &str, doc_id: &str, args: &AddArgs, made: &mut Made) -> Result<BlockSpec> {
    let Some((ty, layout, linked)) = args.kind.database() else {
        return Err(Error::Other(format!("`{}` is not a database kind.", args.kind.name())));
    };
    let name = args.page_name()?;
    let (view_id, database_id) = if linked {
        let (database_id, source_name) =
            resolve_database(ctx, ws, args.db.as_deref().unwrap_or_default()).await?;
        // Both apps name the new view "View of <database>".
        let name = name
            .map(str::to_string)
            .unwrap_or_else(|| format!("View of {source_name}").trim_end().to_string());
        let body = json!({
            "parent_view_id": doc_id,
            "database_id": database_id,
            "layout": layout,
            "name": name,
            "embedded": true,
        });
        let answer = ctx
            .send(
                Method::POST,
                &format!("/api/workspace/{ws}/page-view/{doc_id}/database-view"),
                Some(body),
            )
            .await
            .map_err(|e| {
                Error::Other(format!(
                    "The server did not make a view of that database inside the page. Nothing was added. ({e})"
                ))
            })?;
        (view_id_of(&answer, "database view")?, Some(database_id))
    } else {
        let answer = create_view(ctx, ws, doc_id, layout, name).await?;
        let database_id = answer
            .get("database_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        (view_id_of(&answer, "database")?, database_id)
    };
    let spec = database_spec(ty, doc_id, &view_id, database_id.as_deref());
    made.view_id = Some(view_id);
    made.database_id = database_id;
    Ok(spec)
}

/// `doc add`: make the block for `args` and add it through a Yjs web-update.
/// The answer has `view_id`, `block_id`, `type`, `kind`, `index`, `data` and
/// `update_bytes`, plus `created_view_id` when a page or database was made.
pub async fn add(ctx: &Ctx, args: &AddArgs) -> Result<Value> {
    args.validate()?;
    if matches!(args.kind, Kind::Image | Kind::Video) {
        // The same code as `doc image` and `doc video`.
        let ty = if args.kind == Kind::Video { "video" } else { "image" };
        let mut out = ops::insert_media(
            ctx,
            &args.path,
            ty,
            args.one_source()?,
            args.name.as_deref(),
            args.index,
        )
        .await?;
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
    let ws = ctx.workspace_id().await?;
    let (id, _) = ops::resolve_doc_for_write(ctx, &ws, &args.path).await?;
    // Read first, so a wrong id fails before anything is uploaded or created.
    let doc = fetch_collab_doc(&ctx.client, &ws, &id, COLLAB_TYPE_DOCUMENT)
        .await
        .map_err(|e| not_a_doc(&id, e))?;
    let (spec, made) = build(ctx, &ws, &id, args).await?;
    let before = doc.transact().state_vector();
    let (block_id, at) = insert_tree(&doc, &spec, args.index)?;
    let bytes = push_web_update(&ctx.client, &ws, &id, COLLAB_TYPE_DOCUMENT, &doc, &before)
        .await
        .map_err(|e| match &made.view_id {
            Some(view) => Error::Other(format!(
                "The page {view} was created, but its block was not added to the document: {e}. Remove the page with `appf page trash {view}`, then run this again."
            )),
            None => e,
        })?;
    ops::mark_row_body_filled(ctx, &ws, &args.path).await?;
    let mut out = json!({
        "view_id": id, "block_id": block_id, "type": spec.ty, "kind": args.kind.name(),
        "index": at, "data": spec.data, "update_bytes": bytes,
    });
    if let Some(map) = out.as_object_mut() {
        if let Some(view) = made.view_id {
            map.insert("created_view_id".into(), json!(view));
        }
        if let Some(db) = made.database_id {
            map.insert("database_id".into(), json!(db));
        }
    }
    Ok(out)
}

/// Run `doc add` and print the new block id (the whole answer with --json).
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
    if let Some(url) = out.pointer("/data/url").and_then(Value::as_str) {
        line.push_str(&format!(": {url}"));
    }
    if let Some(view) = out.get("created_view_id").and_then(Value::as_str) {
        let what = if args.kind.database().is_some() { "view" } else { "page" };
        line.push_str(&format!(" (new {what} {view})"));
    }
    println!("{line}");
    Ok(())
}
