use std::fmt;
use std::str::FromStr;

use appf_core::collab::refuse_nested_value;
use appf_core::delta::DeltaOp;
use appf_core::output::{print_json, term_safe_line};
use appf_core::render::is_database_block;
pub use appf_core::web_link::web_app_origin;
use appf_core::{Ctx, Error, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::types::Attrs;
use yrs::{
    Any, Array, Doc, GetString, In, Map, MapPrelim, MapRef, OffsetKind, Out, ReadTxn, Text,
    TextRef, Transact,
};

use crate::edit::{self, map_str, parts, Parts};
use crate::modify::{
    block_map, child_list, data_object, holder_of, read_subtree, type_of, write_copy, CommentIds,
    FIXED_TYPES, TEXT_TYPES, UNCHANGED,
};
use crate::ops;
use crate::slash::image_width;

pub struct Swatch {
    pub name: &'static str,
    pub palette: u8,
    pub text_hex: &'static str,
    pub background_hex: &'static str,
    pub tint: u8,
}

pub const SWATCHES: [Swatch; 14] = [
    swatch("mauve", 14, "#5555e0", "#dcdcf7", 1),
    swatch("lavender", 15, "#8153db", "#e4daf7", 11),
    swatch("lilac", 16, "#9e4cc7", "#edd7f7", 2),
    swatch("mallow", 17, "#b240af", "#f5d7f4", 12),
    swatch("camellia", 18, "#c24279", "#f7d7e5", 3),
    swatch("rose", 1, "#cc4e4e", "#fad9d9", 13),
    swatch("papaya", 2, "#d67240", "#fadfd2", 4),
    swatch("mango", 4, "#e0a416", "#fae9c3", 5),
    swatch("lemon", 5, "#e0bb00", "#faefb9", 14),
    swatch("olive", 6, "#adb204", "#f0f2b3", 6),
    swatch("grass", 8, "#75a828", "#def0c5", 7),
    swatch("jade", 10, "#1c9963", "#cef0e1", 8),
    swatch("azure", 12, "#0877cc", "#d3e6f5", 9),
    swatch("iron", 20, "#666f80", "#dadee5", 10),
];

const fn swatch(
    name: &'static str,
    palette: u8,
    text_hex: &'static str,
    background_hex: &'static str,
    tint: u8,
) -> Swatch {
    Swatch {
        name,
        palette,
        text_hex,
        background_hex,
        tint,
    }
}

const IRON_TINT: u8 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Colour {
    Default,
    Named(&'static str),
    Custom { rgb: String, alpha: Option<String> },
}

impl Colour {
    pub(crate) fn swatch(&self) -> Option<&'static Swatch> {
        match self {
            Colour::Named(name) => SWATCHES.iter().find(|s| s.name == *name),
            _ => None,
        }
    }
}

impl fmt::Display for Colour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Colour::Default => f.write_str("default"),
            Colour::Named(name) => f.write_str(name),
            Colour::Custom { rgb, alpha } => write!(f, "#{rgb}{}", alpha.as_deref().unwrap_or("")),
        }
    }
}

pub fn colour_names() -> String {
    std::iter::once("default")
        .chain(SWATCHES.iter().map(|s| s.name))
        .collect::<Vec<_>>()
        .join(", ")
}

impl FromStr for Colour {
    type Err = String;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        let wanted = raw.trim().to_ascii_lowercase();
        if wanted == "default" {
            return Ok(Colour::Default);
        }
        if let Some(found) = SWATCHES.iter().find(|s| s.name == wanted) {
            return Ok(Colour::Named(found.name));
        }
        if let Some(hex) = wanted.strip_prefix('#') {
            let digits = hex.chars().all(|c| c.is_ascii_hexdigit());
            match hex.len() {
                6 | 8 if digits => {
                    return Ok(Colour::Custom {
                        rgb: hex[..6].to_string(),
                        alpha: (hex.len() == 8).then(|| hex[6..].to_string()),
                    })
                }
                _ => {}
            }
        }
        Err(format!(
            "'{raw}' is not a colour. Give one of {}, or #RRGGBB",
            colour_names()
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Text,
    Background,
}

impl Layer {
    fn keys(self) -> (&'static str, &'static str) {
        match self {
            Layer::Text => ("font_color", "af_text_color"),
            Layer::Background => ("bg_color", "af_background_color"),
        }
    }

    pub(crate) fn token(self, swatch: &Swatch) -> String {
        match self {
            Layer::Text => format!("text-color-{}", swatch.palette),
            Layer::Background => format!("bg-color-{}", swatch.palette),
        }
    }

    fn custom_alpha(self) -> &'static str {
        match self {
            Layer::Text => "ff",
            Layer::Background => "99",
        }
    }

    fn hex(self, swatch: &Swatch) -> &'static str {
        match self {
            Layer::Text => swatch.text_hex,
            Layer::Background => swatch.background_hex,
        }
    }

    fn run_key(self) -> &'static str {
        match self {
            Layer::Text => "text_color",
            Layer::Background => "text_background",
        }
    }
}

pub fn colour_of_marks(layer: Layer, marks: &serde_json::Map<String, Value>) -> Option<Colour> {
    let (value_key, token_key) = layer.keys();
    let stored = |key: &str| marks.get(key).and_then(Value::as_str);
    if let Some(token) = stored(token_key).filter(|token| !token.is_empty()) {
        return SWATCHES
            .iter()
            .find(|swatch| layer.token(swatch) == token)
            .map(|swatch| Colour::Named(swatch.name));
    }
    let argb = stored(value_key)?.strip_prefix("0x")?.to_ascii_lowercase();
    if argb.len() != 8 || !argb.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let (alpha, rgb) = argb.split_at(2);
    Some(Colour::Custom {
        rgb: rgb.to_string(),
        alpha: (alpha != layer.custom_alpha()).then(|| alpha.to_string()),
    })
}

pub fn runs(text: &[DeltaOp]) -> Value {
    text.iter()
        .map(|run| {
            let mut shown = run.clone().into_value();
            if let (Some(marks), Some(shown)) = (&run.attributes, shown.as_object_mut()) {
                for layer in [Layer::Text, Layer::Background] {
                    if let Some(colour) = colour_of_marks(layer, marks) {
                        shown.insert(layer.run_key().into(), colour.to_string().into());
                    }
                }
            }
            shown
        })
        .collect()
}

pub(crate) fn with_runs(mut row: Value, text: &[DeltaOp]) -> Value {
    if let (false, Some(row)) = (text.is_empty(), row.as_object_mut()) {
        row.insert("text".into(), runs(text));
    }
    row
}

pub fn text_marks(layer: Layer, colour: &Colour) -> Vec<(&'static str, Any)> {
    let (value_key, token_key) = layer.keys();
    match colour {
        Colour::Default => vec![(value_key, Any::Null), (token_key, Any::Null)],
        Colour::Custom { rgb, alpha } => {
            let alpha = alpha.as_deref().unwrap_or(layer.custom_alpha());
            vec![
                (value_key, Any::from(format!("0x{alpha}{rgb}"))),
                (token_key, Any::Null),
            ]
        }
        Colour::Named(_) => {
            let swatch = colour.swatch().expect("a named colour has a swatch");
            vec![
                (value_key, Any::from(layer.hex(swatch))),
                (token_key, Any::from(layer.token(swatch).as_str())),
            ]
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Coloured {
    pub ty: String,
    pub spans: usize,
}

fn text_ref(p: &Parts, txn: &impl ReadTxn, block: &MapRef) -> Option<TextRef> {
    let key = map_str(block, txn, "external_id").filter(|k| !k.is_empty())?;
    match p.text_map.as_ref()?.get(txn, &key) {
        Some(Out::YText(text)) => Some(text),
        _ => None,
    }
}

fn offset(text: &str, bytes: usize, kind: OffsetKind) -> u32 {
    match kind {
        OffsetKind::Bytes => bytes as u32,
        OffsetKind::Utf16 => text[..bytes].encode_utf16().count() as u32,
    }
}

pub fn colour_text(
    doc: &Doc,
    id: &str,
    layer: Layer,
    colour: &Colour,
    matching: Option<&str>,
) -> Result<Coloured> {
    format_text(doc, id, text_marks(layer, colour), matching, "to colour")
}

pub(crate) fn format_text(
    doc: &Doc,
    id: &str,
    marks: Vec<(&'static str, Any)>,
    matching: Option<&str>,
    purpose: &str,
) -> Result<Coloured> {
    let p = parts(doc)?;
    let kind = doc.offset_kind();
    let (ty, text, spans) = {
        let txn = doc.transact();
        let block = block_map(&p, &txn, id)?;
        let ty = type_of(&block, &txn);
        let text = text_ref(&p, &txn, &block)
            .filter(|_| TEXT_TYPES.contains(&ty.as_str()))
            .ok_or_else(|| {
                Error::Validation(format!(
                    "Block {id} is a {ty} block; it has no text {purpose}. {UNCHANGED}"
                ))
            })?;
        refuse_nested_value(
            &Out::YText(text.clone()),
            &txn,
            &format!("The text of block {id}"),
        )?;
        let whole = text.get_string(&txn);
        if whole.is_empty() {
            return Err(Error::Validation(format!(
                "Block {id} has no text {purpose}. {UNCHANGED}"
            )));
        }
        let spans: Vec<(u32, u32)> = match matching {
            None => vec![(0, offset(&whole, whole.len(), kind))],
            Some("") => {
                return Err(Error::Validation(format!(
                    "--match needs some text. {UNCHANGED}"
                )))
            }
            Some(part) => whole
                .match_indices(part)
                .map(|(at, found)| {
                    let start = offset(&whole, at, kind);
                    (start, offset(&whole, at + found.len(), kind) - start)
                })
                .collect(),
        };
        if spans.is_empty() {
            return Err(Error::Validation(format!(
                "The text of block {id} does not hold '{}'. The match is exact, with capitals. {UNCHANGED}",
                matching.unwrap_or_default()
            )));
        }
        (ty, text, spans)
    };
    let marks: Attrs = marks
        .into_iter()
        .map(|(key, value)| (key.into(), value))
        .collect();
    let mut txn = doc.transact_mut();
    for (start, len) in &spans {
        text.format(&mut txn, *start, *len, marks.clone());
    }
    txn.commit();
    Ok(Coloured {
        ty,
        spans: spans.len(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Align {
    #[value(help = "Against the left edge, the default")]
    Left,
    #[value(alias = "centre", help = "In the middle")]
    Center,
    #[value(help = "Against the right edge")]
    Right,
}

impl Align {
    pub fn as_str(self) -> &'static str {
        match self {
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
        }
    }
}

pub const ALIGNED_TYPES: [&str; 11] = [
    "paragraph",
    "heading",
    "quote",
    "todo_list",
    "bulleted_list",
    "numbered_list",
    "toggle_list",
    "callout",
    "image",
    "video",
    "pdf",
];

pub const BACKGROUND_TYPES: [&str; 9] = [
    "paragraph",
    "heading",
    "quote",
    "todo_list",
    "bulleted_list",
    "numbered_list",
    "toggle_list",
    "callout",
    "outline",
];

const FILLED_BY_DEFAULT: [&str; 2] = ["callout", "outline"];

#[derive(Debug, Clone, PartialEq)]
pub struct DataChange {
    pub ty: String,
    pub changed: bool,
}

pub(crate) fn change_data(
    doc: &Doc,
    id: &str,
    allowed: &[&str],
    what: &str,
    change: impl FnOnce(&str, &mut serde_json::Map<String, Value>) -> Result<()>,
) -> Result<DataChange> {
    let p = parts(doc)?;
    let (block, ty, data, before) = {
        let txn = doc.transact();
        if id == p.page_id {
            return Err(Error::Validation(format!(
                "Block {id} is the page itself; it has no {what}. {UNCHANGED}"
            )));
        }
        let block = block_map(&p, &txn, id)?;
        let ty = type_of(&block, &txn);
        if !allowed.contains(&ty.as_str()) {
            return Err(Error::Validation(format!(
                "Block {id} is a {ty} block, and the AppFlowy web app gives no {what} to it. It does for: {}. {UNCHANGED}",
                allowed.join(", ")
            )));
        }
        let data = data_object(&block, &txn, id)?;
        (block, ty, data.clone(), data)
    };
    let mut data = data;
    change(&ty, &mut data)?;
    if data == before {
        return Ok(DataChange { ty, changed: false });
    }
    let mut txn = doc.transact_mut();
    block.insert(
        &mut txn,
        "data",
        serde_json::to_string(&Value::Object(data))?,
    );
    txn.commit();
    Ok(DataChange { ty, changed: true })
}

pub fn align_block(doc: &Doc, id: &str, align: Align) -> Result<DataChange> {
    change_data(doc, id, &ALIGNED_TYPES, "alignment", |_, data| {
        data.insert("align".into(), Value::from(align.as_str()));
        Ok(())
    })
}

pub fn tint(number: u8) -> String {
    format!("appflowy_them_color_tint{number}")
}

fn a_block_colour_has_a_name() -> Error {
    Error::Validation(format!(
        "A block takes a colour by name, as in the web app: {}. {UNCHANGED}",
        colour_names()
    ))
}

pub fn colour_block(doc: &Doc, id: &str, colour: &Colour) -> Result<DataChange> {
    change_data(
        doc,
        id,
        &BACKGROUND_TYPES,
        "background colour",
        |ty, data| {
            let filled = FILLED_BY_DEFAULT.contains(&ty);
            let current = data.get("bgColor").and_then(Value::as_str).unwrap_or("");
            let value = match colour {
                Colour::Custom { .. } => return Err(a_block_colour_has_a_name()),
                Colour::Default if filled && !current.is_empty() && current != tint(IRON_TINT) => {
                    Value::from(tint(IRON_TINT))
                }
                Colour::Default if current.is_empty() => return Ok(()),
                Colour::Default => Value::Null,
                Colour::Named(_) => {
                    let swatch = colour.swatch().expect("a named colour has a swatch");
                    if filled && swatch.tint == IRON_TINT {
                        return Err(Error::Validation(format!(
                        "A {ty} block has no Iron background in the web app; its default colour is that grey already. {UNCHANGED}"
                    )));
                    }
                    Value::from(tint(swatch.tint))
                }
            };
            data.insert("bgColor".into(), value);
            Ok(())
        },
    )
}

pub(crate) const CALLOUT_TYPES: [&str; 1] = ["callout"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalloutTextColour(Colour);

impl CalloutTextColour {
    fn tint(&self) -> u8 {
        self.0.swatch().map_or(IRON_TINT, |swatch| swatch.tint)
    }
}

impl fmt::Display for CalloutTextColour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

pub fn callout_text_colour_names() -> String {
    std::iter::once("default")
        .chain(
            SWATCHES
                .iter()
                .filter(|swatch| swatch.tint != IRON_TINT)
                .map(|swatch| swatch.name),
        )
        .collect::<Vec<_>>()
        .join(", ")
}

impl FromStr for CalloutTextColour {
    type Err = String;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        let taken = match raw.parse::<Colour>() {
            Ok(Colour::Default) => Some(Colour::Default),
            Ok(named) => named
                .swatch()
                .is_some_and(|swatch| swatch.tint != IRON_TINT)
                .then_some(named),
            Err(_) => None,
        };
        taken.map(CalloutTextColour).ok_or_else(|| {
            format!(
                "'{raw}' is not a text colour of a callout. Give one of {}",
                callout_text_colour_names()
            )
        })
    }
}

pub fn callout_text_colour(doc: &Doc, id: &str, colour: &CalloutTextColour) -> Result<DataChange> {
    change_data(
        doc,
        id,
        &CALLOUT_TYPES,
        "text colour of its own",
        |_, data| {
            data.insert("textColor".into(), Value::from(tint(colour.tint())));
            Ok(())
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ImageWidth {
    Fill,
    Pixels(f64),
}

impl FromStr for ImageWidth {
    type Err = String;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        if raw.trim().eq_ignore_ascii_case("default") {
            return Ok(ImageWidth::Fill);
        }
        image_width(raw)
            .map(ImageWidth::Pixels)
            .map_err(|e| format!("{e}, or `default` for the width of the text"))
    }
}

impl fmt::Display for ImageWidth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageWidth::Fill => f.write_str("the width of the text"),
            ImageWidth::Pixels(width) => write!(f, "{} pixels", ops::width_value(*width)),
        }
    }
}

const SIZED_TYPES: [&str; 1] = ["image"];

pub fn resize_image(doc: &Doc, id: &str, width: ImageWidth) -> Result<DataChange> {
    change_data(doc, id, &SIZED_TYPES, "width", |_, data| {
        match width {
            ImageWidth::Fill if !data.contains_key("width") => return Ok(()),
            ImageWidth::Fill => data.remove("width"),
            ImageWidth::Pixels(width) => data.insert("width".into(), ops::width_value(width)),
        };
        data.remove("height");
        Ok(())
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Duplicated {
    pub block_id: String,
    pub parent: String,
    pub index: u32,
    pub ids: Vec<(String, String)>,
}

const PAGE_HOLDERS: [&str; 2] = ["sub_page", "linked_page"];

pub fn duplicate_block(doc: &Doc, id: &str) -> Result<Duplicated> {
    let p = parts(doc)?;
    if id == p.page_id {
        return Err(Error::Validation(format!(
            "Block {id} is the page itself. To copy the whole page, use `appf page duplicate <PATH>`. {UNCHANGED}"
        )));
    }
    let (sources, parent, target, at) = {
        let txn = doc.transact();
        let block = block_map(&p, &txn, id)?;
        let ty = type_of(&block, &txn);
        if FIXED_TYPES.contains(&ty.as_str()) {
            return Err(Error::Validation(format!(
                "Block {id} is a {ty} block, a fixed part of a table or of columns; the web app does not duplicate it on its own. Duplicate the whole table or columns block. {UNCHANGED}"
            )));
        }
        let Some((parent, _, index)) = holder_of(&p, &txn, id) else {
            return Err(Error::Validation(format!(
                "Block {id} is in no child list, so there is no place for a copy beside it. {UNCHANGED}"
            )));
        };
        let sources = read_subtree(&p, &txn, id)?;
        for source in &sources {
            let ty = source
                .fields
                .iter()
                .find_map(|(key, value)| match value {
                    Any::String(ty) if key == "ty" => Some(ty.to_string()),
                    _ => None,
                })
                .unwrap_or_default();
            if PAGE_HOLDERS.contains(&ty.as_str()) || is_database_block(&ty) {
                return Err(Error::Validation(format!(
                    "Block {} is a {ty} block. The web app copies the page or database it shows as well, and appf does not do that; use `appf page duplicate` for a page. {UNCHANGED}",
                    source.old_id
                )));
            }
        }
        let holder = block_map(&p, &txn, &parent)?;
        let Some(target) = child_list(&p, &txn, &holder) else {
            return Err(Error::Validation(format!(
                "Block {parent} has no child list in this document. {UNCHANGED}"
            )));
        };
        (sources, parent, target, index + 1)
    };
    let mut txn = doc.transact_mut();
    write_copy(
        &mut txn,
        &p,
        &sources,
        &parent,
        &target,
        at,
        CommentIds::Drop,
    );
    txn.commit();
    Ok(Duplicated {
        block_id: sources[0].new_id.clone(),
        parent,
        index: at,
        ids: sources.into_iter().map(|s| (s.old_id, s.new_id)).collect(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TurnKind {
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
        help = "To-do list item, not ticked"
    )]
    Todo,
    #[value(alias = "toggle", help = "Toggle list")]
    ToggleList,
    #[value(help = "Quote")]
    Quote,
    #[value(help = "Callout, with the web app's default icon")]
    Callout,
    #[value(help = "Code block, plain text")]
    Code,
}

pub const CALLOUT_DATA_ICON: &str =
    r#"{"groupName":"mail","iconName":"chat-bubble-typing-oval","color":""}"#;

impl TurnKind {
    pub fn block(self) -> (&'static str, Value) {
        match self {
            TurnKind::Text => ("paragraph", json!({})),
            TurnKind::Heading1 => ("heading", json!({"level": 1})),
            TurnKind::Heading2 => ("heading", json!({"level": 2})),
            TurnKind::Heading3 => ("heading", json!({"level": 3})),
            TurnKind::BulletedList => ("bulleted_list", json!({})),
            TurnKind::NumberedList => ("numbered_list", json!({})),
            TurnKind::Todo => ("todo_list", json!({"checked": false})),
            TurnKind::ToggleList => ("toggle_list", json!({"collapsed": false})),
            TurnKind::Quote => ("quote", json!({})),
            TurnKind::Callout => (
                "callout",
                json!({"icon": CALLOUT_DATA_ICON, "icon_type": "icon", "version": 1}),
            ),
            TurnKind::Code => ("code", json!({"language": "plaintext"})),
        }
    }
}

const TURNABLE_TYPES: [&str; 9] = TEXT_TYPES;

const HOLDS_BLOCKS: [&str; 7] = [
    "paragraph",
    "todo_list",
    "bulleted_list",
    "numbered_list",
    "toggle_list",
    "quote",
    "callout",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Turned {
    pub block_id: String,
    pub from: String,
    pub ty: String,
    pub changed: bool,
    pub ids: Vec<(String, String)>,
}

fn ensure_text(doc: &Doc, p: &Parts, block: &MapRef, id: &str) -> Result<()> {
    let (key, link, has_text) = {
        let txn = doc.transact();
        let own = map_str(block, &txn, "external_id").filter(|k| !k.is_empty());
        if own.is_none() {
            for field in ["external_id", "external_type"] {
                if let Some(value) = block.get(&txn, field) {
                    refuse_nested_value(&value, &txn, &format!("The {field} of block {id}"))?;
                }
            }
        }
        if p.text_map.is_none() {
            if let Some(existing) = p.meta.get(&txn, "text_map") {
                refuse_nested_value(&existing, &txn, "The document's text map")?;
            }
        }
        let link = own.is_none();
        let key = own.unwrap_or_else(|| id.to_string());
        let has_text = p
            .text_map
            .as_ref()
            .is_some_and(|texts| texts.get(&txn, &key).is_some());
        (key, link, has_text)
    };
    if has_text && !link {
        return Ok(());
    }
    let mut txn = doc.transact_mut();
    if !has_text {
        let texts = match &p.text_map {
            Some(map) => map.clone(),
            None => p.meta.insert(
                &mut txn,
                "text_map",
                MapPrelim::from_iter(Vec::<(&str, In)>::new()),
            ),
        };
        texts.insert(&mut txn, key.as_str(), TextPrelim::new(""));
    }
    if link {
        block.insert(&mut txn, "external_id", key.as_str());
        block.insert(&mut txn, "external_type", "text");
    }
    txn.commit();
    Ok(())
}

pub fn turn_into(doc: &Doc, id: &str, kind: TurnKind) -> Result<Turned> {
    let (ty, data) = kind.block();
    let data_json = serde_json::to_string(&data)?;
    let p = parts(doc)?;
    let (block, from, has_kids) = {
        let txn = doc.transact();
        if id == p.page_id {
            return Err(Error::Validation(format!(
                "Block {id} is the page itself; it cannot become another kind. {UNCHANGED}"
            )));
        }
        let block = block_map(&p, &txn, id)?;
        let from = type_of(&block, &txn);
        if !TURNABLE_TYPES.contains(&from.as_str()) {
            return Err(Error::Validation(format!(
                "Block {id} is a {from} block. The web app's Turn into is for blocks of text: {}. {UNCHANGED}",
                TURNABLE_TYPES.join(", ")
            )));
        }
        let level = data_object(&block, &txn, id)?.get("level").cloned();
        if from == ty && (ty != "heading" || level.as_ref() == data.get("level")) {
            return Ok(Turned {
                block_id: id.to_string(),
                from: from.clone(),
                ty: from,
                changed: false,
                ids: Vec::new(),
            });
        }
        let has_kids = child_list(&p, &txn, &block).is_some_and(|kids| kids.len(&txn) > 0);
        (block, from, has_kids)
    };
    ensure_text(doc, &p, &block, id)?;
    if !has_kids || HOLDS_BLOCKS.contains(&ty) {
        let mut txn = doc.transact_mut();
        block.insert(&mut txn, "ty", ty);
        block.insert(&mut txn, "data", data_json);
        txn.commit();
        return Ok(Turned {
            block_id: id.to_string(),
            from,
            ty: ty.to_string(),
            changed: true,
            ids: Vec::new(),
        });
    }
    let p = parts(doc)?;
    let (root, lifted, parent, target, index) = {
        let txn = doc.transact();
        let Some((parent, _, index)) = holder_of(&p, &txn, id) else {
            return Err(Error::Validation(format!(
                "Block {id} is in no child list, so it has no place in the document. {UNCHANGED}"
            )));
        };
        let holder = block_map(&p, &txn, &parent)?;
        let Some(target) = child_list(&p, &txn, &holder) else {
            return Err(Error::Validation(format!(
                "Block {parent} has no child list in this document. {UNCHANGED}"
            )));
        };
        let mut subtree = read_subtree(&p, &txn, id)?;
        let kids = std::mem::take(&mut subtree[0].kids);
        subtree.truncate(1);
        let mut root = subtree;
        for (key, value) in root[0].fields.iter_mut() {
            match key.as_str() {
                "ty" => *value = Any::from(ty),
                "data" => *value = Any::from(data_json.as_str()),
                _ => {}
            }
        }
        root[0].has_text_id = true;
        let mut lifted = Vec::new();
        for kid in kids {
            lifted.push(read_subtree(&p, &txn, &kid)?);
        }
        (root, lifted, parent, target, index)
    };
    let mut txn = doc.transact_mut();
    write_copy(
        &mut txn,
        &p,
        &root,
        &parent,
        &target,
        index,
        CommentIds::Keep,
    );
    for (offset, subtree) in lifted.iter().enumerate() {
        let at = index + 1 + offset as u32;
        write_copy(
            &mut txn,
            &p,
            subtree,
            &parent,
            &target,
            at,
            CommentIds::Keep,
        );
    }
    txn.commit();
    drop(txn);
    edit::remove_blocks(doc, &[id.to_string()])?;
    let mut ids = vec![(id.to_string(), root[0].new_id.clone())];
    for source in lifted.into_iter().flatten() {
        ids.push((source.old_id, source.new_id));
    }
    Ok(Turned {
        block_id: root[0].new_id.clone(),
        from,
        ty: ty.to_string(),
        changed: true,
        ids,
    })
}

pub fn block_link(base_url: &str, workspace_id: &str, view_id: &str, block_id: &str) -> String {
    format!(
        "{}/app/{workspace_id}/{view_id}?blockId={}",
        web_app_origin(base_url),
        query_value(block_id)
    )
}

fn query_value(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

pub fn block_in_page(doc: &Doc, id: &str) -> Result<String> {
    let p = parts(doc)?;
    if id == p.page_id {
        return Err(Error::Validation(format!(
            "Block {id} is the page itself. For the link to the page, use the link of the page without ?blockId."
        )));
    }
    let txn = doc.transact();
    let block = block_map(&p, &txn, id)?;
    Ok(type_of(&block, &txn))
}

fn refuse_row_link(path: &str) -> Result<()> {
    if path.trim().starts_with("row:") {
        return Err(Error::Validation(
            "A link to a block works for a page; the body of a database row has no page of its own in the web app's address. Open the row in the app to link to it.".into(),
        ));
    }
    Ok(())
}

pub async fn link(ctx: &Ctx, path: &str, block_id: &str) -> Result<Value> {
    refuse_row_link(path)?;
    let open = ops::OpenDoc::existing(ctx, path).await?;
    let ty = block_in_page(&open.doc, block_id)?;
    let base = ctx.client.base_url().await;
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": ty,
        "link": block_link(&base, &open.ws, &open.id, block_id),
    }))
}

pub(crate) async fn push_changed(ctx: &Ctx, open: &ops::OpenDoc, changed: bool) -> Result<usize> {
    if changed {
        open.push(ctx).await
    } else {
        Ok(0)
    }
}

pub async fn text_colour(
    ctx: &Ctx,
    path: &str,
    block_id: &str,
    layer: Layer,
    colour: &Colour,
    matching: Option<&str>,
) -> Result<Value> {
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = colour_text(&open.doc, block_id, layer, colour, matching)?;
    let bytes = open.push(ctx).await?;
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": done.ty,
        "colour": colour.to_string(), "spans": done.spans, "update_bytes": bytes,
    }))
}

pub async fn align(ctx: &Ctx, path: &str, block_id: &str, align: Align) -> Result<Value> {
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = align_block(&open.doc, block_id, align)?;
    let bytes = push_changed(ctx, &open, done.changed).await?;
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": done.ty,
        "align": align.as_str(), "changed": done.changed, "update_bytes": bytes,
    }))
}

pub async fn block_background(
    ctx: &Ctx,
    path: &str,
    block_id: &str,
    colour: &Colour,
) -> Result<Value> {
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = colour_block(&open.doc, block_id, colour)?;
    let bytes = push_changed(ctx, &open, done.changed).await?;
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": done.ty,
        "colour": colour.to_string(), "changed": done.changed, "update_bytes": bytes,
    }))
}

pub async fn callout_text(
    ctx: &Ctx,
    path: &str,
    block_id: &str,
    colour: &CalloutTextColour,
) -> Result<Value> {
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = callout_text_colour(&open.doc, block_id, colour)?;
    let bytes = push_changed(ctx, &open, done.changed).await?;
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": done.ty,
        "colour": colour.to_string(), "changed": done.changed, "update_bytes": bytes,
    }))
}

pub async fn image_width_of(
    ctx: &Ctx,
    path: &str,
    block_id: &str,
    width: ImageWidth,
) -> Result<Value> {
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = resize_image(&open.doc, block_id, width)?;
    let bytes = push_changed(ctx, &open, done.changed).await?;
    let stored = match width {
        ImageWidth::Fill => Value::Null,
        ImageWidth::Pixels(width) => ops::width_value(width),
    };
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": done.ty,
        "width": stored, "changed": done.changed, "update_bytes": bytes,
    }))
}

fn id_map(ids: Vec<(String, String)>) -> serde_json::Map<String, Value> {
    ids.into_iter()
        .map(|(old, new)| (old, Value::String(new)))
        .collect()
}

pub async fn duplicate(ctx: &Ctx, path: &str, block_id: &str) -> Result<Value> {
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = duplicate_block(&open.doc, block_id)?;
    let bytes = open.push(ctx).await?;
    Ok(json!({
        "view_id": open.id, "source_block_id": block_id, "block_id": done.block_id,
        "parent": done.parent, "index": done.index, "ids": id_map(done.ids),
        "update_bytes": bytes,
    }))
}

pub async fn turn(ctx: &Ctx, path: &str, block_id: &str, kind: TurnKind) -> Result<Value> {
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = turn_into(&open.doc, block_id, kind)?;
    let bytes = push_changed(ctx, &open, done.changed).await?;
    Ok(json!({
        "view_id": open.id, "old_block_id": block_id, "block_id": done.block_id,
        "from": done.from, "type": done.ty, "changed": done.changed,
        "ids": id_map(done.ids), "update_bytes": bytes,
    }))
}

pub(crate) const BLOCK_ID_HELP: &str = "Block id, as `appf doc blocks --all` shows it";
const COLOUR_HELP: &str = "default, mauve, lavender, lilac, mallow, camellia, rose, papaya, mango, lemon, olive, grass, jade, azure, iron, or #RRGGBB";

#[derive(Debug, Args)]
pub struct TextColourArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(allow_hyphen_values = true, help = BLOCK_ID_HELP)]
    block_id: String,
    #[arg(value_name = "COLOR", help = COLOUR_HELP)]
    colour: Colour,
    #[arg(
        long = "match",
        value_name = "TEXT",
        allow_hyphen_values = true,
        help = "Colour only this text, each place it is in the block (exact, with capitals). Default: the whole text of the block"
    )]
    matching: Option<String>,
}

#[derive(Debug, Args)]
pub struct AlignArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(allow_hyphen_values = true, help = BLOCK_ID_HELP)]
    block_id: String,
    #[arg(
        value_enum,
        help = "Where the line, the image, the video or the PDF stands"
    )]
    align: Align,
}

#[derive(Debug, Args)]
pub struct BlockColourArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(allow_hyphen_values = true, help = BLOCK_ID_HELP)]
    block_id: String,
    #[arg(
        value_name = "COLOR",
        help = "default, mauve, lavender, lilac, mallow, camellia, rose, papaya, mango, lemon, olive, grass, jade, azure, iron"
    )]
    colour: Colour,
}

#[derive(Debug, Args)]
pub struct CalloutTextColourArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(
        allow_hyphen_values = true,
        help = "Block id of the callout, as `appf doc blocks --all` shows it"
    )]
    block_id: String,
    #[arg(
        value_name = "COLOR",
        help = "default (the grey of a new callout), mauve, lavender, lilac, mallow, camellia, rose, papaya, mango, lemon, olive, grass, jade, azure"
    )]
    colour: CalloutTextColour,
}

#[derive(Debug, Args)]
pub struct ImageWidthArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(
        allow_hyphen_values = true,
        help = "Block id of the image, as `appf doc blocks --all` shows it"
    )]
    block_id: String,
    #[arg(
        value_name = "PIXELS",
        allow_negative_numbers = true,
        help = "Width of the image in the page, in pixels; decimals such as 347.65 are kept, as the web app keeps them. `default` takes the width away: the image fills the width of the text"
    )]
    width: ImageWidth,
}

#[derive(Debug, Args)]
pub struct LinkArgs {
    #[arg(help = "Space/Page path or document id")]
    path: String,
    #[arg(allow_hyphen_values = true, help = BLOCK_ID_HELP)]
    block_id: String,
}

#[derive(Debug, Args)]
pub struct BlockArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(allow_hyphen_values = true, help = BLOCK_ID_HELP)]
    block_id: String,
}

#[derive(Debug, Args)]
pub struct TurnIntoArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(allow_hyphen_values = true, help = BLOCK_ID_HELP)]
    block_id: String,
    #[arg(value_enum, help = "The new kind of the block")]
    kind: TurnKind,
}

pub(crate) fn say(line: String) {
    println!("{}", term_safe_line(&line));
}

fn s(out: &Value, key: &str) -> String {
    out.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn changed(out: &Value) -> bool {
    out.get("changed").and_then(Value::as_bool) != Some(false)
}

pub async fn run_text_colour(ctx: &Ctx, args: TextColourArgs, layer: Layer) -> Result<()> {
    let out = text_colour(
        ctx,
        &args.path,
        &args.block_id,
        layer,
        &args.colour,
        args.matching.as_deref(),
    )
    .await?;
    if ctx.json {
        print_json(&out);
        return Ok(());
    }
    let what = match layer {
        Layer::Text => "Text colour",
        Layer::Background => "Text background",
    };
    let spans = out.get("spans").and_then(Value::as_u64).unwrap_or(0);
    let place = match args.matching.as_deref() {
        None => "the whole text".to_string(),
        Some(_) => format!("{spans} place(s)"),
    };
    say(format!(
        "{what} {} on {place} of {} block {}.",
        args.colour,
        s(&out, "type"),
        args.block_id
    ));
    Ok(())
}

pub async fn run_align(ctx: &Ctx, args: AlignArgs) -> Result<()> {
    let out = align(ctx, &args.path, &args.block_id, args.align).await?;
    if ctx.json {
        print_json(&out);
    } else if changed(&out) {
        say(format!(
            "Aligned {} block {} to the {}.",
            s(&out, "type"),
            args.block_id,
            args.align.as_str()
        ));
    } else {
        say(format!(
            "Block {} is aligned to the {} already. {UNCHANGED}",
            args.block_id,
            args.align.as_str()
        ));
    }
    Ok(())
}

pub async fn run_block_background(ctx: &Ctx, args: BlockColourArgs) -> Result<()> {
    let out = block_background(ctx, &args.path, &args.block_id, &args.colour).await?;
    if ctx.json {
        print_json(&out);
    } else if changed(&out) {
        say(format!(
            "Background of {} block {}: {}.",
            s(&out, "type"),
            args.block_id,
            args.colour
        ));
    } else {
        say(format!(
            "Block {} has that background already. {UNCHANGED}",
            args.block_id
        ));
    }
    Ok(())
}

pub async fn run_callout_text_colour(ctx: &Ctx, args: CalloutTextColourArgs) -> Result<()> {
    let out = callout_text(ctx, &args.path, &args.block_id, &args.colour).await?;
    if ctx.json {
        print_json(&out);
    } else if changed(&out) {
        say(format!(
            "Text colour of callout block {}: {}.",
            args.block_id, args.colour
        ));
    } else {
        say(format!(
            "Callout block {} has that text colour already. {UNCHANGED}",
            args.block_id
        ));
    }
    Ok(())
}

pub async fn run_image_width(ctx: &Ctx, args: ImageWidthArgs) -> Result<()> {
    let out = image_width_of(ctx, &args.path, &args.block_id, args.width).await?;
    if ctx.json {
        print_json(&out);
    } else if changed(&out) {
        say(format!(
            "Width of image block {}: {}.",
            args.block_id, args.width
        ));
    } else {
        say(format!(
            "Image block {} has that width already. {UNCHANGED}",
            args.block_id
        ));
    }
    Ok(())
}

pub async fn run_duplicate(ctx: &Ctx, args: BlockArgs) -> Result<()> {
    let out = duplicate(ctx, &args.path, &args.block_id).await?;
    if ctx.json {
        print_json(&out);
        return Ok(());
    }
    let inside = out
        .get("ids")
        .and_then(Value::as_object)
        .map_or(0, |ids| ids.len().saturating_sub(1));
    let tail = match inside {
        0 => String::new(),
        n => format!(" with the {n} block(s) inside it"),
    };
    say(format!(
        "Copied block {}{tail}. The copy is {}, right below it.",
        args.block_id,
        s(&out, "block_id")
    ));
    Ok(())
}

pub async fn run_turn_into(ctx: &Ctx, args: TurnIntoArgs) -> Result<()> {
    let out = turn(ctx, &args.path, &args.block_id, args.kind).await?;
    if ctx.json {
        print_json(&out);
        return Ok(());
    }
    if !changed(&out) {
        say(format!(
            "Block {} is a {} block already. {UNCHANGED}",
            args.block_id,
            s(&out, "type")
        ));
        return Ok(());
    }
    let new_id = s(&out, "block_id");
    let tail = if new_id == args.block_id {
        String::new()
    } else {
        format!(
            " It cannot hold blocks, so the blocks inside it now follow it, and they and the block have new ids: it is now {new_id}."
        )
    };
    say(format!(
        "Turned {} block {} into a {} block.{tail}",
        s(&out, "from"),
        args.block_id,
        s(&out, "type")
    ));
    Ok(())
}

pub async fn run_link(ctx: &Ctx, args: LinkArgs) -> Result<()> {
    let out = link(ctx, &args.path, &args.block_id).await?;
    if ctx.json {
        print_json(&out);
    } else {
        say(s(&out, "link"));
    }
    Ok(())
}
