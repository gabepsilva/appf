use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use appf_core::collab::refuse_nested_value;
use appf_core::collab_doc::COLLAB_TYPE_DOCUMENT;
use appf_core::collab_edit::{fetch_collab_doc, push_web_update};
use appf_core::delta::DeltaOp;
use appf_core::markdown::{parse_content_to_blocks, parse_rich_text, Block};
use appf_core::ctx::is_uuid;
use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::text_input::{read_text_file, read_text_from};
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
    #[value(alias = "todo-list", alias = "to-do", help = "To-do list item. --checked ticks it")]
    Todo,
    #[value(alias = "toggle", help = "Toggle list: a line that folds what is under it")]
    ToggleList,
    #[value(help = "Toggle heading 1")]
    ToggleHeading1,
    #[value(help = "Toggle heading 2")]
    ToggleHeading2,
    #[value(help = "Toggle heading 3")]
    ToggleHeading3,
    #[value(help = "Quote")]
    Quote,
    #[value(help = "Callout. --icon sets the emoji")]
    Callout,
    #[value(help = "Code block. Code from TEXT, --file or standard input; --language names the language")]
    Code,
    #[value(help = "Mermaid diagram (a code block with the language `mermaid`; web app only)")]
    Mermaid,
    #[value(help = "Divider line")]
    Divider,
    #[value(alias = "math-equation", alias = "equation", help = "Math equation block. Formula from --formula or TEXT")]
    Math,
    #[value(help = "Image, from --url or --file (the same as `doc image`)")]
    Image,
    #[value(help = "Video, from --url or --file (the same as `doc video`)")]
    Video,
    #[value(help = "File attachment, from --url or --file")]
    File,
    #[value(alias = "link-preview", help = "Link preview card for --url (the web app calls it Bookmark)")]
    Bookmark,
    #[value(help = "Embedded link for --url")]
    Embed,
    #[value(alias = "photo-gallery", alias = "multi-image", help = "Photo gallery, from one or more --url and --file")]
    Gallery,
    #[value(help = "Outline: the table of contents of the page")]
    Outline,
    #[value(help = "2, 3 or 4 columns side by side (--count). --text, once per column, gives the Markdown of each")]
    Columns,
    #[value(alias = "simple-table", help = "Table: empty with --rows and --cols, or filled from a Markdown table in TEXT, --file or standard input")]
    Table,
    #[value(alias = "subpage", help = "New page under this page, and the block that shows it. TEXT is its name")]
    SubPage,
    #[value(alias = "link-to-page", alias = "linked-doc", help = "Paragraph with a link to the page --page (the apps' \"Link to page\")")]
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
    #[value(alias = "linked-kanban", help = "Board view of the database --db, shown inside the page")]
    LinkedBoard,
    #[value(help = "Calendar view of the database --db, shown inside the page")]
    LinkedCalendar,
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
            Columns => &["--cols", "--text"],
            Table => &["TEXT", "--file", "--rows", "--cols"],
            SubPage | Grid | Board | Calendar => &["TEXT", "--name"],
            PageLink => &["TEXT", "--page"],
            Date => &["TEXT", "--date"],
            InlineMath => &["TEXT", "--formula"],
            LinkedGrid | LinkedBoard | LinkedCalendar => &["TEXT", "--name", "--db"],
        }
    }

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

#[derive(Debug, Clone, Args)]
pub struct AddArgs {
    #[arg(help = "Space/Page path or document id")]
    pub path: String,
    #[arg(value_enum, help = "The slash-menu item to add")]
    pub kind: Kind,
    #[arg(help = "The text of the block; Markdown marks such as **bold** work. For `code` and `table`, `-` reads standard input")]
    pub text: Option<String>,
    #[arg(long, value_name = "N", help = "Top-level position, 0 is the top. Default: the end")]
    pub index: Option<u32>,
    #[arg(long, help = "todo: start with the box ticked")]
    pub checked: bool,
    #[arg(long, value_name = "EMOJI", help = "callout: the emoji in front. Default: the pin the desktop app uses")]
    pub icon: Option<Box<str>>,
    #[arg(long, value_name = "LANG", help = "code: the language, for example rust")]
    pub language: Option<String>,
    #[arg(long, value_name = "LOCAL", help = "file, image, video, gallery: a local file to upload. code, mermaid: read the text from this file. table: read the Markdown table from this file")]
    pub file: Vec<PathBuf>,
    #[arg(long, help = "file, image, video, bookmark, embed, gallery: a link on the web")]
    pub url: Vec<String>,
    #[arg(long, help = "math, inline-math: the formula in LaTeX")]
    pub formula: Option<Box<str>>,
    #[arg(long, help = "file, video: the name shown. sub-page and databases: the name of the new page")]
    pub name: Option<String>,
    #[arg(long, value_name = "R", help = "table: number of rows of an empty table. Default 2")]
    pub rows: Option<u32>,
    #[arg(long, visible_alias = "count", value_name = "C", help = "table: number of columns of an empty table, default 2. columns: how many, 2, 3 or 4; default 2, or one per --text")]
    pub cols: Option<u32>,
    #[arg(long = "text", value_name = "MARKDOWN", help = "columns: the Markdown of one column. Give it once per column, from left to right")]
    pub column_text: Vec<String>,
    #[arg(long, value_name = "PATH", help = "page-link: Space/Page path or view id of the page to link to")]
    pub page: Option<String>,
    #[arg(long, help = "date: YYYY-MM-DD, or YYYY-MM-DDTHH:MM to show a time too. Default: today")]
    pub date: Option<Box<str>>,
    #[arg(long, value_name = "PATH", help = "linked-grid, linked-board, linked-calendar: path or view id of the database to show")]
    pub db: Option<String>,
}

impl AddArgs {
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
            column_text: Vec::new(),
            page: None,
            date: None,
            db: None,
        }
    }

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
            ("--text", !self.column_text.is_empty()),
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

pub fn link_preview_spec(url: &str, preview_type: &str) -> BlockSpec {
    BlockSpec::bare("link_preview", json!({"url": url, "preview_type": preview_type}))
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
        .map(|_| BlockSpec::container("simple_column", json!({"ratio": ratio}), vec![empty_paragraph()]))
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

pub fn database_spec(ty: &str, parent_id: &str, view_id: &str, database_id: Option<&str>) -> BlockSpec {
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
    inline_spec(
        before,
        inline_op(json!({"mention": {"type": "date", "date": date, "include_time": include_time}})),
    )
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

fn number(text: &str, len: usize, min: u32, max: u32) -> Option<u32> {
    if text.len() != len || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| (min..=max).contains(n))
}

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

struct Parts {
    page_id: String,
    blocks: MapRef,
    meta: MapRef,
    children_map: MapRef,
    text_map: Option<MapRef>,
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

fn parts(doc: &Doc) -> Result<Parts> {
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

pub fn insert_tree(doc: &Doc, spec: &BlockSpec, index: Option<u32>) -> Result<(String, u32)> {
    if spec.text.is_none() && spec.children.is_empty() {
        return edit::insert_media_block(doc, &spec.ty, &spec.data, index);
    }
    let p = parts(doc)?;
    if p.text_map.is_none() {
        let txn = doc.transact();
        if let Some(existing) = p.meta.get(&txn, "text_map") {
            refuse_nested_value(&existing, &txn, "The document's text map")?;
        }
    }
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

pub fn blank_start(doc: &Doc) -> Result<Option<String>> {
    let p = parts(doc)?;
    let txn = doc.transact();
    if p.root.len(&txn) != 1 {
        return Ok(None);
    }
    let Some(Out::Any(Any::String(id))) = p.root.get(&txn, 0) else {
        return Ok(None);
    };
    Ok(is_empty_paragraph(&p, &txn, &id).then(|| id.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlankState {
    Alone,
    AboveOtherBlocks,
    NoLongerBlankOnTop,
}

pub fn blank_state(doc: &Doc, blank: &str) -> Result<BlankState> {
    let p = parts(doc)?;
    let txn = doc.transact();
    let on_top = p.root.get(&txn, 0).and_then(edit::block_id).as_deref() == Some(blank);
    if !on_top || !is_empty_paragraph(&p, &txn, blank) {
        return Ok(BlankState::NoLongerBlankOnTop);
    }
    let holds_other_blocks = p.root.iter(&txn).filter_map(edit::block_id).any(|id| {
        id != blank && matches!(p.blocks.get(&txn, &id), Some(Out::YMap(_)))
    });
    Ok(if holds_other_blocks {
        BlankState::AboveOtherBlocks
    } else {
        BlankState::Alone
    })
}

fn is_default_data(key: &str, value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Bool(true) => false,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => {
            text.is_empty() || matches!((key, text.as_str()), ("align", "left") | ("textDirection", "ltr"))
        }
        Value::Array(items) => items.is_empty(),
        Value::Object(entries) => entries.is_empty(),
    }
}

fn is_empty_paragraph(p: &Parts, txn: &impl ReadTxn, id: &str) -> bool {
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

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn local_today() -> (i64, i64, i64) {
    let secs = now_ms() / 1000;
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

fn not_a_doc(id: &str, e: Error) -> Error {
    match e.status() {
        Some(404) => Error::Other(format!(
            "No document with id {id}. Check the path with `appf ls`, or that it is a page and not a database. ({e})"
        )),
        _ => ops::split_if_too_large(e),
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
                let count = self.column_count();
                if !(2..=4).contains(&count) {
                    let instead = if count > 4 {
                        "For more side by side, use `appf doc add <PATH> table --rows 1 --cols N`."
                    } else {
                        "For a single column, use `appf doc add <PATH> text`."
                    };
                    return Err(Error::Validation(format!(
                        "`columns` takes --count 2, 3 or 4 (the same as --cols 2, 3 or 4), as the apps' menu does. {instead}"
                    )));
                }
                if self.column_text.len() > count as usize {
                    return Err(Error::Validation(format!(
                        "There are {} --text for {count} columns. Give --text once per column at most.",
                        self.column_text.len()
                    )));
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

#[derive(Default)]
struct Made {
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

async fn resolve_database(ctx: &Ctx, ws: &str, arg: &str) -> Result<(String, String)> {
    let list = ctx.get(&format!("/api/workspace/{ws}/database"), &[]).await?;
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
        Err(e) if is_uuid(trimmed) => return find(trimmed).ok_or(e),
        Err(e) => return Err(e),
    };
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
        Kind::Columns => columns_with(args.column_count(), &args.column_text)?,
        Kind::Table => match args.given_text("table")? {
            Some(markdown) => table_from_markdown(&markdown)?,
            None => table_spec(args.rows.unwrap_or(2), args.cols.unwrap_or(2)),
        },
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

async fn build_database(ctx: &Ctx, ws: &str, doc_id: &str, args: &AddArgs, made: &mut Made) -> Result<BlockSpec> {
    let Some((ty, layout, linked)) = args.kind.database() else {
        return Err(Error::Other(format!("`{}` is not a database kind.", args.kind.name())));
    };
    let name = args.page_name()?;
    let (view_id, database_id) = if linked {
        let (database_id, source_name) =
            resolve_database(ctx, ws, args.db.as_deref().unwrap_or_default()).await?;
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

fn how_to_remove(kind: Kind, view: &str) -> String {
    match kind.database() {
        Some((_, _, false)) => "It is inside a new database under this page: find that database with `appf ls <PATH>` and remove it with `appf page trash`".into(),
        _ => format!("Remove it with `appf page trash {view}`"),
    }
}

pub async fn add(ctx: &Ctx, args: &AddArgs) -> Result<Value> {
    args.validate()?;
    if matches!(args.kind, Kind::Image | Kind::Video) {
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
    let doc = fetch_collab_doc(&ctx.client, &ws, &id, COLLAB_TYPE_DOCUMENT)
        .await
        .map_err(|e| not_a_doc(&id, e))?;
    let (spec, made) = build(ctx, &ws, &id, args).await?;
    let before = doc.transact().state_vector();
    let blank = blank_start(&doc)?;
    let (block_id, at) = insert_tree(&doc, &spec, args.index)?;
    let at = drop_blank_start(&doc, blank.as_deref(), at)?;
    let bytes = push_web_update(&ctx.client, &ws, &id, COLLAB_TYPE_DOCUMENT, &doc, &before)
        .await
        .map_err(|e| match &made.view_id {
            Some(view) => Error::Other(format!(
                "The {} {view} was created, but its block was not added to the document: {e}. {}, then run this again.",
                if args.kind.database().is_some() { "view" } else { "page" },
                how_to_remove(args.kind, view)
            )),
            None => e,
        })?;
    ops::mark_row_body_filled(ctx, &ws, &args.path).await?;
    let mut out = json!({
        "view_id": id, "block_id": block_id, "type": spec.ty, "kind": args.kind.name(),
        "index": at, "data": spec.data, "update_bytes": bytes,
    });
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
    if let Some(url) = out.pointer("/data/url").and_then(Value::as_str) {
        line.push_str(&format!(": {url}"));
    }
    if let Some(view) = out.get("created_view_id").and_then(Value::as_str) {
        let what = if args.kind.database().is_some() { "view" } else { "page" };
        line.push_str(&format!(" (new {what} {view})"));
    }
    if out.get("replaced_empty_paragraph").is_some() {
        line.push_str(" (in place of the page's empty first paragraph)");
    }
    println!("{}", term_safe_line(&line));
    Ok(())
}
