use std::collections::{HashMap, HashSet};
use std::io::IsTerminal as _;

use appf_core::collab::refuse_nested_value;
use appf_core::collab_doc::replace_block_text;
use appf_core::delta::DeltaOp;
use appf_core::markdown::{parse_rich_text, parse_rich_text_checked};
use appf_core::mention_lookup::{keep_reminder_ids, Mentions};
use appf_core::output::{print_json, print_table, term_safe_line};
use appf_core::render::{is_database_block, unwritable_inline_objects, writable_inline_objects};
use appf_core::text_input::read_text_from;
use appf_core::{Ctx, Error, Result};
use clap::Args;
use serde_json::{json, Value};
use yrs::types::text::{TextPrelim, YChange};
use yrs::types::{Attrs, Delta};
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, Text,
    Transact, TransactionMut,
};

use crate::actions::with_runs;
use crate::comment::COMMENT_IDS_KEY;
use crate::edit::{self, block_id as plain_id, map_str, parts, Parts};
use crate::ops;

pub const TEXT_TYPES: [&str; 9] = [
    "paragraph",
    "heading",
    "quote",
    "todo_list",
    "bulleted_list",
    "numbered_list",
    "toggle_list",
    "callout",
    "code",
];

pub const HOLDER_TYPES: [&str; 10] = [
    "page",
    "paragraph",
    "todo_list",
    "bulleted_list",
    "numbered_list",
    "toggle_list",
    "quote",
    "callout",
    "simple_table_cell",
    "simple_column",
];

pub const FIXED_TYPES: [&str; 5] = [
    "page",
    "simple_table_row",
    "simple_table_cell",
    "simple_column",
    "table/cell",
];

pub(crate) const UNCHANGED: &str = "Nothing was changed.";

const TABLE_AND_COLUMN_PARTS: [&str; 7] = [
    "simple_table",
    "simple_table_row",
    "simple_table_cell",
    "simple_columns",
    "simple_column",
    "table",
    "table/cell",
];

fn rm_block_id(id: &str) -> String {
    if id.starts_with('-') {
        format!("-- {id}")
    } else {
        id.to_string()
    }
}

const BLOCKS_ADD_MAKES: [&str; 10] = [
    "image",
    "video",
    "audio",
    "file",
    "pdf",
    "divider",
    "math_equation",
    "link_preview",
    "multi_image",
    "outline",
];

fn instead_of_text(ty: &str, id: &str) -> String {
    match ty {
        "page" => "To change the title, use `appf page rename <PATH> <NEW_NAME>`; for a row, change its title cell with `appf db row set`.".into(),
        _ if TABLE_AND_COLUMN_PARTS.contains(&ty) => "Its text is in the paragraphs inside it: take the id of one from `appf doc blocks <PATH> --all`.".into(),
        "sub_page" | "linked_page" => "To rename the page it shows, use `appf page rename <PATH> <NEW_NAME>` with the path of that page.".into(),
        _ if is_database_block(ty) => "To rename the database it shows, do it in the AppFlowy app.".into(),
        _ if !BLOCKS_ADD_MAKES.contains(&ty) => "Change it in the AppFlowy app.".into(),
        _ => format!(
            "To replace it, run `appf doc rm-block <PATH> {}`, then `appf doc add <PATH> <KIND>`.",
            rm_block_id(id)
        ),
    }
}

pub(crate) fn unknown_block(id: &str) -> Error {
    Error::Validation(format!(
        "Block {id} is not in this document. Run `appf doc blocks --all` to see the ids. {UNCHANGED}"
    ))
}

pub(crate) fn block_map(p: &Parts, txn: &impl ReadTxn, id: &str) -> Result<MapRef> {
    match p.blocks.get(txn, id) {
        Some(Out::YMap(block)) => Ok(block),
        _ => Err(unknown_block(id)),
    }
}

pub(crate) fn type_of(block: &MapRef, txn: &impl ReadTxn) -> String {
    map_str(block, txn, "ty").unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextChange {
    pub ty: String,
    pub text_id: Option<String>,
    pub checked: Option<bool>,
}

pub fn set_block_text(
    doc: &Doc,
    id: &str,
    text: Option<&str>,
    checked: Option<bool>,
) -> Result<TextChange> {
    set_block_text_as(doc, id, text, None, checked)
}

pub fn set_block_text_as(
    doc: &Doc,
    id: &str,
    text: Option<&str>,
    written: Option<Vec<DeltaOp>>,
    checked: Option<bool>,
) -> Result<TextChange> {
    if text.is_none() && checked.is_none() {
        return Err(Error::Validation(format!(
            "Give the new text, or --checked. {UNCHANGED}"
        )));
    }
    let p = parts(doc)?;
    let (block, ty, new_data, text_key, make_text, link_text) = {
        let txn = doc.transact();
        let block = block_map(&p, &txn, id)?;
        let ty = type_of(&block, &txn);
        if text.is_some() && !TEXT_TYPES.contains(&ty.as_str()) {
            return Err(Error::Validation(format!(
                "Block {id} is a {ty} block; it has no text to change. {} {UNCHANGED}",
                instead_of_text(&ty, id)
            )));
        }
        if text.is_some_and(|t| t.contains('\n')) && ty != "code" {
            return Err(Error::Validation(format!(
                "The text has more than one line, and set-text takes one line for a {ty} block. Write <br> for a line break inside the block, or add new blocks at the end with `appf doc append <PATH>`. {UNCHANGED}"
            )));
        }
        let new_data = match checked {
            None => None,
            Some(_) if ty != "todo_list" => {
                return Err(Error::Validation(format!(
                    "--checked is for a to-do block; block {id} is a {ty} block. {UNCHANGED}"
                )))
            }
            Some(value) => Some(checked_data(&block, &txn, id, value)?),
        };
        let mut text_key = None;
        let mut make_text = false;
        let mut link_text = false;
        if text.is_some() {
            let key = match map_str(&block, &txn, "external_id").filter(|k| !k.is_empty()) {
                Some(key) => key,
                None => {
                    for field in ["external_id", "external_type"] {
                        if let Some(value) = block.get(&txn, field) {
                            let what = format!("The {field} of block {id}");
                            refuse_nested_value(&value, &txn, &what)?;
                        }
                    }
                    link_text = true;
                    id.to_string()
                }
            };
            match &p.text_map {
                Some(texts) => make_text = texts.get(&txn, &key).is_none(),
                None => {
                    if let Some(existing) = p.meta.get(&txn, "text_map") {
                        refuse_nested_value(&existing, &txn, "The document's text map")?;
                    }
                    make_text = true;
                }
            }
            text_key = Some(key);
        }
        (block, ty, new_data, text_key, make_text, link_text)
    };

    if let (Some(text), Some(key)) = (text, &text_key) {
        if make_text || link_text {
            let mut txn = doc.transact_mut();
            let texts = match &p.text_map {
                Some(map) => map.clone(),
                None => p.meta.insert(
                    &mut txn,
                    "text_map",
                    MapPrelim::from_iter(Vec::<(&str, In)>::new()),
                ),
            };
            if make_text {
                texts.insert(&mut txn, key.as_str(), TextPrelim::new(""));
            }
            if link_text {
                block.insert(&mut txn, "external_id", key.as_str());
                block.insert(&mut txn, "external_type", "text");
            }
            txn.commit();
        }
        let ops = if ty == "code" {
            vec![DeltaOp::plain(text)]
        } else {
            written.unwrap_or_else(|| parse_rich_text(text))
        };
        replace_block_text(doc, id, &ops, &TEXT_TYPES)?;
    }
    if let Some(data) = new_data {
        let mut txn = doc.transact_mut();
        block.insert(&mut txn, "data", data);
        txn.commit();
    }
    Ok(TextChange {
        ty,
        text_id: text_key,
        checked,
    })
}

pub(crate) fn text_of(p: &Parts, txn: &impl ReadTxn, block: &MapRef) -> Vec<DeltaOp> {
    let text = map_str(block, txn, "external_id")
        .filter(|key| !key.is_empty())
        .and_then(|key| p.text_map.as_ref()?.get(txn, &key));
    if let Some(Out::YText(text)) = text {
        return text
            .diff(txn, YChange::identity)
            .into_iter()
            .map(|piece| DeltaOp {
                insert: piece.insert.to_string(txn),
                attributes: piece.attributes.map(|attributes| {
                    attributes
                        .iter()
                        .map(|(key, value)| {
                            (
                                key.to_string(),
                                serde_json::to_value(value).unwrap_or_default(),
                            )
                        })
                        .collect()
                }),
            })
            .collect();
    }
    map_str(block, txn, "data")
        .and_then(|data| serde_json::from_str::<Value>(&data).ok())
        .and_then(|data| serde_json::from_value(data.get("delta")?.clone()).ok())
        .unwrap_or_default()
}

pub fn current_text(doc: &Doc, id: &str) -> Option<(String, Vec<DeltaOp>)> {
    let p = parts(doc).ok()?;
    let txn = doc.transact();
    let block = block_map(&p, &txn, id).ok()?;
    Some((type_of(&block, &txn), text_of(&p, &txn, &block)))
}

pub fn refuse_to_drop_inline_objects(id: &str, old: &[DeltaOp], new: &[DeltaOp]) -> Result<()> {
    let fixed = unwritable_inline_objects(old);
    if !fixed.is_empty() {
        return Err(Error::Validation(format!(
            "The text of block {id} holds {fixed}, which set-text cannot write, so the new text would drop it. Change the text in the AppFlowy app, or give --replace-all to drop it. {UNCHANGED}"
        )));
    }
    let dropped = writable_inline_objects(old).beyond(&writable_inline_objects(new));
    if dropped.is_empty() {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "The new text drops {dropped} that block {id} holds. Write each one as `appf doc get` prints it, for example @[Plan](PAGE_ID) or $a^2$, or give --replace-all to drop it. {UNCHANGED}"
    )))
}

pub fn commented_threads(text: &[DeltaOp]) -> Vec<String> {
    let mut threads: Vec<String> = Vec::new();
    let marks = text
        .iter()
        .filter_map(|op| op.attributes.as_ref()?.get(COMMENT_IDS_KEY));
    for mark in marks {
        let ids = match mark {
            Value::Array(ids) => ids.iter().filter_map(Value::as_str).collect(),
            Value::String(id) => vec![id.as_str()],
            _ => Vec::new(),
        };
        for id in ids.into_iter().filter(|id| !id.is_empty()) {
            if !threads.iter().any(|known| known == id) {
                threads.push(id.to_string());
            }
        }
    }
    threads
}

pub fn refuse_to_drop_comment_marks(id: &str, old: &[DeltaOp]) -> Result<()> {
    let threads = commented_threads(old);
    if threads.is_empty() {
        return Ok(());
    }
    let what = match threads.len() {
        1 => "a comment".to_string(),
        n => format!("{n} comments"),
    };
    Err(Error::Validation(format!(
        "The text of block {id} has {what} on it. A new text takes the comment marks off: the comments then lose the text they belong to and no longer show in the Comments panel. Change the text in the AppFlowy app, or give --replace-all to write it all the same. {UNCHANGED}"
    )))
}

fn checked_data(block: &MapRef, txn: &impl ReadTxn, id: &str, checked: bool) -> Result<String> {
    let mut data = data_object(block, txn, id)?;
    data.insert("checked".into(), Value::Bool(checked));
    Ok(serde_json::to_string(&Value::Object(data))?)
}

pub(crate) fn data_object(
    block: &MapRef,
    txn: &impl ReadTxn,
    id: &str,
) -> Result<serde_json::Map<String, Value>> {
    Ok(match block.get(txn, "data") {
        None | Some(Out::Any(Any::Null)) => serde_json::Map::new(),
        Some(Out::Any(Any::String(raw))) if raw.trim().is_empty() => serde_json::Map::new(),
        Some(Out::Any(Any::String(raw))) => match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Object(map)) => map,
            _ => {
                return Err(Error::Validation(format!(
                    "The data of block {id} is not a JSON object, and appf does not overwrite it. {UNCHANGED}"
                )))
            }
        },
        Some(other) => {
            refuse_nested_value(&other, txn, &format!("The data of block {id}"))?;
            return Err(Error::Validation(format!(
                "The data of block {id} is not text, and appf does not overwrite it. {UNCHANGED}"
            )));
        }
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    Before(String),
    After(String),
    Into(String),
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    pub block_id: String,
    pub parent: String,
    pub index: u32,
    pub ids: Vec<(String, String)>,
    pub changed: bool,
}

pub(crate) type Piece = (Any, Option<Box<Attrs>>);

pub(crate) struct Source {
    pub(crate) old_id: String,
    pub(crate) new_id: String,
    pub(crate) fields: Vec<(String, Any)>,
    pub(crate) kids: Vec<String>,
    pub(crate) text: Option<Vec<Piece>>,
    pub(crate) has_text_id: bool,
}

pub(crate) fn child_list(p: &Parts, txn: &impl ReadTxn, block: &MapRef) -> Option<ArrayRef> {
    let key = map_str(block, txn, "children")?;
    match p.children_map.get(txn, &key) {
        Some(Out::YArray(list)) => Some(list),
        _ => None,
    }
}

pub(crate) fn holder_of(
    p: &Parts,
    txn: &impl ReadTxn,
    id: &str,
) -> Option<(String, ArrayRef, u32)> {
    let (key, list, index) = p.children_map.iter(txn).find_map(|(key, out)| match out {
        Out::YArray(list) => list
            .iter(txn)
            .position(|o| plain_id(o).as_deref() == Some(id))
            .map(|index| (key.to_string(), list, index as u32)),
        _ => None,
    })?;
    let parent = p.blocks.iter(txn).find_map(|(block_id, out)| match out {
        Out::YMap(block) => (map_str(&block, txn, "children").as_deref() == Some(key.as_str()))
            .then(|| block_id.to_string()),
        _ => None,
    })?;
    Some((parent, list, index))
}

fn ancestors(p: &Parts, txn: &impl ReadTxn, id: &str) -> Vec<(String, String, String)> {
    let mut seen = HashSet::new();
    let mut chain = Vec::new();
    let mut current = id.to_string();
    while seen.insert(current.clone()) {
        let Some((parent, _, _)) = holder_of(p, txn, &current) else {
            break;
        };
        let ty = block_map(p, txn, &parent).map_or_else(|_| String::new(), |b| type_of(&b, txn));
        chain.push((current, parent.clone(), ty));
        current = parent;
    }
    chain
}

pub(crate) fn move_the_whole(p: &Parts, txn: &impl ReadTxn, id: &str) -> String {
    ancestors(p, txn, id)
        .into_iter()
        .find_map(|(_, parent, ty)| match ty.as_str() {
            "simple_table" | "table" => Some(("table", parent)),
            "simple_columns" => Some(("columns block", parent)),
            _ => None,
        })
        .map_or_else(String::new, |(what, whole)| {
            format!("To move the whole {what}, run `appf doc move-block <PATH> {whole}` with the place you want. ")
        })
}

fn beside_instead(p: &Parts, txn: &impl ReadTxn, id: &str) -> String {
    ancestors(p, txn, id)
        .into_iter()
        .find(|(_, _, ty)| HOLDER_TYPES.contains(&ty.as_str()))
        .map_or_else(
            || "Use --top or --bottom instead.".to_string(),
            |(outer, _, _)| format!("Use `--before {outer}` or `--after {outer}` instead."),
        )
}

pub(crate) fn read_subtree(p: &Parts, txn: &impl ReadTxn, id: &str) -> Result<Vec<Source>> {
    let mut seen: HashSet<String> = HashSet::from([id.to_string()]);
    let mut stack = vec![id.to_string()];
    let mut out = Vec::new();
    while let Some(bid) = stack.pop() {
        let Some(Out::YMap(block)) = p.blocks.get(txn, &bid) else {
            continue;
        };
        refuse_nested_value(&Out::YMap(block.clone()), txn, &format!("Block {bid}"))?;
        let fields: Vec<(String, Any)> = block
            .iter(txn)
            .filter_map(|(key, value)| match value {
                Out::Any(any) => Some((key.to_string(), any)),
                _ => None,
            })
            .collect();
        let mut kids = Vec::new();
        if let Some(key) = map_str(&block, txn, "children") {
            if let Some(list) = p.children_map.get(txn, &key) {
                let what = format!("The child list {key} of block {bid}");
                refuse_nested_value(&list, txn, &what)?;
                if let Out::YArray(list) = list {
                    for kid in list.iter(txn).filter_map(plain_id) {
                        let is_block = matches!(p.blocks.get(txn, &kid), Some(Out::YMap(_)));
                        if is_block && seen.insert(kid.clone()) {
                            kids.push(kid);
                        }
                    }
                }
            }
        }
        let text_id = map_str(&block, txn, "external_id").filter(|k| !k.is_empty());
        let mut text = None;
        if let (Some(texts), Some(key)) = (&p.text_map, &text_id) {
            if let Some(value) = texts.get(txn, key) {
                let what = format!("The text {key} of block {bid}");
                refuse_nested_value(&value, txn, &what)?;
                if let Out::YText(value) = value {
                    text = Some(
                        value
                            .diff(txn, YChange::identity)
                            .into_iter()
                            .filter_map(|piece| match piece.insert {
                                Out::Any(any) => Some((any, piece.attributes)),
                                _ => None,
                            })
                            .collect(),
                    );
                }
            }
        }
        stack.extend(kids.iter().rev().cloned());
        out.push(Source {
            old_id: bid,
            new_id: edit::new_block_id(),
            fields,
            kids,
            text,
            has_text_id: text_id.is_some(),
        });
    }
    Ok(out)
}

fn remap_reference(raw: &Any, ids: &HashMap<String, String>) -> Option<Any> {
    let as_text = matches!(raw, Any::String(_));
    let json = match raw {
        Any::String(s) => s.to_string(),
        other => {
            let mut buf = String::new();
            other.to_json(&mut buf);
            buf
        }
    };
    let mut reference: Value = serde_json::from_str(&json).ok()?;
    let list = reference.get_mut("blockIds")?.as_array_mut()?;
    let mut changed = false;
    for item in list.iter_mut() {
        if let Some(new_id) = item.as_str().and_then(|old| ids.get(old)) {
            *item = Value::String(new_id.clone());
            changed = true;
        }
    }
    if !changed {
        return None;
    }
    let json = serde_json::to_string(&reference).ok()?;
    if as_text {
        Some(Any::from(json.as_str()))
    } else {
        Any::from_json(&json).ok()
    }
}

fn copied_text(
    pieces: &[Piece],
    ids: &HashMap<String, String>,
    comments: CommentIds,
) -> Vec<Delta<In>> {
    pieces
        .iter()
        .map(|(insert, attributes)| {
            let mut attributes = attributes.clone();
            if let Some(attrs) = attributes.as_mut() {
                if comments == CommentIds::Drop {
                    attrs.remove("comment-ids");
                }
                if let Some(remapped) = attrs.get("reference").and_then(|r| remap_reference(r, ids))
                {
                    attrs.insert("reference".into(), remapped);
                }
            }
            Delta::Inserted(In::Any(insert.clone()), attributes)
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommentIds {
    Keep,
    Drop,
}

pub(crate) fn write_copy(
    txn: &mut TransactionMut,
    p: &Parts,
    sources: &[Source],
    parent_id: &str,
    target: &ArrayRef,
    at: u32,
    comments: CommentIds,
) {
    let ids: HashMap<String, String> = sources
        .iter()
        .map(|s| (s.old_id.clone(), s.new_id.clone()))
        .collect();
    let parent_of: HashMap<&str, &str> = sources
        .iter()
        .flat_map(|s| s.kids.iter().map(|kid| (kid.as_str(), s.new_id.as_str())))
        .collect();
    for source in sources {
        let new_id = source.new_id.as_str();
        let new_parent = parent_of
            .get(source.old_id.as_str())
            .copied()
            .unwrap_or(parent_id);
        let mut fields: Vec<(&str, In)> = source
            .fields
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "id" | "children" | "parent"))
            .map(|(key, value)| match key.as_str() {
                "external_id" if source.has_text_id => (key.as_str(), In::from(new_id)),
                _ => (key.as_str(), In::Any(value.clone())),
            })
            .collect();
        fields.push(("id", In::from(new_id)));
        fields.push(("children", In::from(new_id)));
        fields.push(("parent", In::from(new_parent)));
        p.blocks.insert(txn, new_id, MapPrelim::from_iter(fields));
        let kids: Vec<In> = source
            .kids
            .iter()
            .filter_map(|kid| ids.get(kid))
            .map(|kid| In::from(kid.as_str()))
            .collect();
        p.children_map.insert(txn, new_id, ArrayPrelim::from(kids));
        if let (Some(texts), Some(pieces)) = (&p.text_map, &source.text) {
            let text = texts.insert(txn, new_id, TextPrelim::new(""));
            let delta = copied_text(pieces, &ids, comments);
            if !delta.is_empty() {
                text.apply_delta(txn, delta);
            }
        }
    }
    if let Some(root) = sources.first() {
        target.insert(txn, at, In::from(root.new_id.as_str()));
    }
}

pub struct MovePlan {
    root: String,
    parent: String,
    index: u32,
    blocks: Vec<(String, Vec<(String, Any)>)>,
}

impl MovePlan {
    pub fn moved(&self) -> Moved {
        Moved {
            block_id: self.root.clone(),
            parent: self.parent.clone(),
            index: self.index,
            ids: self
                .blocks
                .iter()
                .map(|(id, _)| (id.clone(), id.clone()))
                .collect(),
            changed: true,
        }
    }

    pub fn ids(&self) -> Vec<String> {
        self.blocks.iter().map(|(id, _)| id.clone()).collect()
    }
}

pub enum Planned {
    AlreadyThere(Moved),
    Go(MovePlan),
}

pub fn move_block(doc: &Doc, id: &str, place: &Place) -> Result<Moved> {
    match plan_move(doc, id, place)? {
        Planned::AlreadyThere(moved) => Ok(moved),
        Planned::Go(plan) => {
            take_out(doc, &plan)?;
            put_back(doc, &plan)?;
            Ok(plan.moved())
        }
    }
}

pub fn plan_move(doc: &Doc, id: &str, place: &Place) -> Result<Planned> {
    let p = parts(doc)?;
    if id == p.page_id {
        return Err(Error::Validation(format!(
            "Block {id} is the page itself; it cannot be moved. To move the page in the page tree, use `appf page move <PATH> <NEW_PARENT_PATH>`. {UNCHANGED}"
        )));
    }
    let txn = doc.transact();
    let block = block_map(&p, &txn, id)?;
    let ty = type_of(&block, &txn);
    if FIXED_TYPES.contains(&ty.as_str()) {
        return Err(Error::Validation(format!(
            "Block {id} is a {ty} block, a fixed part of a table or of columns; it does not move on its own. {}{UNCHANGED}",
            move_the_whole(&p, &txn, id)
        )));
    }
    let Some((from_parent, from_list, from_index)) = holder_of(&p, &txn, id) else {
        return Err(Error::Validation(format!(
            "Block {id} is in no child list, so it has no place in the document to move from. {UNCHANGED}"
        )));
    };
    let (parent_id, beside) = match place {
        Place::Top | Place::Bottom => (p.page_id.clone(), None),
        Place::Into(target) => {
            block_map(&p, &txn, target)?;
            (target.clone(), None)
        }
        Place::Before(target) | Place::After(target) => {
            block_map(&p, &txn, target)?;
            if target == id {
                return Err(Error::Validation(format!(
                    "A block cannot go before or after itself. {UNCHANGED}"
                )));
            }
            if *target == p.page_id {
                return Err(Error::Validation(format!(
                    "Block {target} is the page itself; nothing goes before or after it. Use --top or --bottom. {UNCHANGED}"
                )));
            }
            let Some((parent, _, index)) = holder_of(&p, &txn, target) else {
                return Err(Error::Validation(format!(
                    "Block {target} is in no child list, so nothing can go beside it. {UNCHANGED}"
                )));
            };
            (parent, Some((target, index)))
        }
    };
    let sources = read_subtree(&p, &txn, id)?;
    if sources.iter().any(|s| s.old_id == parent_id) {
        return Err(Error::Validation(format!(
            "Block {id} cannot move into itself or into a block inside it. Pick a block outside it; `appf doc blocks <PATH> --all` shows what is inside what. {UNCHANGED}"
        )));
    }
    let parent = block_map(&p, &txn, &parent_id)?;
    let parent_ty = type_of(&parent, &txn);
    if !HOLDER_TYPES.contains(&parent_ty.as_str()) {
        return Err(Error::Validation(match beside {
            Some((target, _)) => format!(
                "Block {target} sits inside a {parent_ty} block; other blocks do not go beside it. {} {UNCHANGED}",
                beside_instead(&p, &txn, target)
            ),
            None => format!(
                "Block {parent_id} is a {parent_ty} block; blocks do not go inside it. {} {UNCHANGED}",
                beside_instead(&p, &txn, &parent_id)
            ),
        }));
    }
    let Some(target) = child_list(&p, &txn, &parent) else {
        return Err(Error::Validation(format!(
            "Block {parent_id} has no child list in this document. {UNCHANGED}"
        )));
    };
    let len = target.len(&txn);
    let at = match (place, beside) {
        (Place::Top, _) => 0,
        (Place::Before(_), Some((_, index))) => index,
        (Place::After(_), Some((_, index))) => index + 1,
        _ => len,
    };
    let same_parent = from_parent == parent_id;
    if same_parent && (at == from_index || at == from_index + 1) {
        return Ok(Planned::AlreadyThere(Moved {
            block_id: id.to_string(),
            parent: parent_id,
            index: from_index,
            ids: Vec::new(),
            changed: false,
        }));
    }
    let from_ty = block_map(&p, &txn, &from_parent).map(|b| type_of(&b, &txn))?;
    if from_ty == "simple_column" && from_list.len(&txn) == 1 {
        return Err(Error::Validation(format!(
            "Block {id} is the only block of its column, and a column needs one block. Move another block in first with `appf doc move-block <PATH> <OTHER_ID> --into {}`, then move this one. {UNCHANGED}",
            from_parent
        )));
    }
    let final_index = if same_parent && from_index < at {
        at - 1
    } else {
        at
    };
    Ok(Planned::Go(MovePlan {
        root: id.to_string(),
        parent: parent_id,
        index: final_index,
        blocks: sources.into_iter().map(|s| (s.old_id, s.fields)).collect(),
    }))
}

pub fn take_out(doc: &Doc, plan: &MovePlan) -> Result<()> {
    let p = parts(doc)?;
    let mut txn = doc.transact_mut();
    let lists: Vec<ArrayRef> = p
        .children_map
        .iter(&txn)
        .filter_map(|(_, out)| match out {
            Out::YArray(list) => Some(list),
            _ => None,
        })
        .collect();
    for list in &lists {
        remove_every(&mut txn, list, &plan.root);
    }
    for (id, _) in &plan.blocks {
        p.blocks.remove(&mut txn, id);
    }
    txn.commit();
    Ok(())
}

fn remove_every(txn: &mut TransactionMut, list: &ArrayRef, id: &str) {
    while let Some(i) = list
        .iter(txn)
        .position(|o| plain_id(o).as_deref() == Some(id))
    {
        list.remove(txn, i as u32);
    }
}

pub fn put_back(doc: &Doc, plan: &MovePlan) -> Result<()> {
    let p = parts(doc)?;
    let mut txn = doc.transact_mut();
    let target = match p.blocks.get(&txn, &plan.parent) {
        Some(Out::YMap(parent)) => child_list(&p, &txn, &parent),
        _ => None,
    };
    let Some(target) = target else {
        return Err(Error::Other(format!(
            "Block {} was taken out of its old place, but block {} is no longer in the document to take it. Someone else changed the page at the same time.",
            plan.root, plan.parent
        )));
    };
    for (id, fields) in &plan.blocks {
        let fields: Vec<(&str, In)> = fields
            .iter()
            .map(|(key, value)| match key.as_str() {
                "parent" if *id == plan.root => (key.as_str(), In::from(plan.parent.as_str())),
                _ => (key.as_str(), In::Any(value.clone())),
            })
            .collect();
        let children = fields.iter().find_map(|(key, value)| match (key, value) {
            (&"children", In::Any(Any::String(k))) => Some(k.to_string()),
            _ => None,
        });
        let text = fields.iter().find_map(|(key, value)| match (key, value) {
            (&"external_id", In::Any(Any::String(k))) if !k.is_empty() => Some(k.to_string()),
            _ => None,
        });
        p.blocks
            .insert(&mut txn, id.as_str(), MapPrelim::from_iter(fields));
        if let Some(key) = children {
            if !matches!(p.children_map.get(&txn, &key), Some(Out::YArray(_))) {
                p.children_map
                    .insert(&mut txn, key, ArrayPrelim::from(Vec::<In>::new()));
            }
        }
        if let (Some(texts), Some(key)) = (&p.text_map, text) {
            if !matches!(texts.get(&txn, &key), Some(Out::YText(_))) {
                texts.insert(&mut txn, key, TextPrelim::new(""));
            }
        }
    }
    let at = plan.index.min(target.len(&txn));
    target.insert(&mut txn, at, In::from(plan.root.as_str()));
    txn.commit();
    Ok(())
}

pub fn untangle_move(doc: &Doc, plan: &MovePlan) -> Result<bool> {
    untangle_keeping(doc, &plan.ids(), Some((&plan.root, plan.index)))
}

pub fn untangle(doc: &Doc, ids: &[String]) -> Result<bool> {
    untangle_keeping(doc, ids, None)
}

fn copy_to_keep(list: &ArrayRef, txn: &TransactionMut, id: &str, wanted: Option<u32>) -> usize {
    let places: Vec<u32> = list
        .iter(txn)
        .enumerate()
        .filter(|(_, o)| plain_id(o.clone()).as_deref() == Some(id))
        .map(|(at, _)| at as u32)
        .collect();
    let Some(wanted) = wanted else {
        return 0;
    };
    (0..places.len())
        .min_by_key(|&copy| (places[copy] - copy as u32).abs_diff(wanted))
        .unwrap_or(0)
}

fn untangle_keeping(doc: &Doc, ids: &[String], root_at: Option<(&str, u32)>) -> Result<bool> {
    let p = parts(doc)?;
    let mut txn = doc.transact_mut();
    let mut changed = false;
    for id in ids {
        let own_list = match p.blocks.get(&txn, id) {
            Some(Out::YMap(block)) => map_str(&block, &txn, "parent").and_then(|parent| {
                match p.blocks.get(&txn, &parent) {
                    Some(Out::YMap(parent)) => map_str(&parent, &txn, "children"),
                    _ => None,
                }
            }),
            _ => continue,
        };
        let holders: Vec<(String, ArrayRef, usize)> = p
            .children_map
            .iter(&txn)
            .filter_map(|(key, out)| match out {
                Out::YArray(list) => {
                    let count = list
                        .iter(&txn)
                        .filter(|o| plain_id(o.clone()).as_deref() == Some(id.as_str()))
                        .count();
                    (count > 0).then(|| (key.to_string(), list, count))
                }
                _ => None,
            })
            .collect();
        if holders.len() == 1 && holders[0].2 == 1 {
            continue;
        }
        let keep = holders
            .iter()
            .position(|(key, _, _)| Some(key) == own_list.as_ref())
            .unwrap_or(0);
        let wanted = root_at
            .filter(|(root, _)| *root == id.as_str())
            .map(|(_, index)| index);
        for (i, (_, list, _)) in holders.iter().enumerate() {
            let keep_copy = (i == keep).then(|| copy_to_keep(list, &txn, id, wanted));
            let (mut at, mut copy) = (0, 0);
            while at < list.len(&txn) {
                let is_it = list
                    .get(&txn, at)
                    .and_then(plain_id)
                    .is_some_and(|o| o == *id);
                if is_it && keep_copy != Some(copy) {
                    list.remove(&mut txn, at);
                    changed = true;
                } else {
                    at += 1;
                }
                copy += usize::from(is_it);
            }
        }
    }
    txn.commit();
    Ok(changed)
}

pub struct NewText<'t> {
    pub text: Option<&'t str>,
    pub checked: Option<bool>,
    pub replace_all: bool,
    pub notify: bool,
}

pub async fn set_text(
    ctx: &Ctx,
    path: &str,
    block_id: &str,
    text: Option<&str>,
    checked: Option<bool>,
    replace_all: bool,
) -> Result<Value> {
    let change = NewText {
        text,
        checked,
        replace_all,
        notify: false,
    };
    set_text_and_tell(ctx, path, block_id, &change).await
}

pub async fn set_text_and_tell(
    ctx: &Ctx,
    path: &str,
    block_id: &str,
    new: &NewText<'_>,
) -> Result<Value> {
    let NewText {
        text,
        checked,
        replace_all,
        notify,
    } = *new;
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let mut mentions = Mentions::new(ctx, &open.ws, Some(&open.id));
    let mut written = None;
    if let (Some(_), false) = (text, replace_all) {
        if let Some((_, old)) = current_text(&open.doc, block_id) {
            refuse_to_drop_comment_marks(block_id, &old)?;
        }
    }
    let current = current_text(&open.doc, block_id).filter(|(ty, _)| ty != "code");
    if let (Some(text), Some((_, old))) = (text, &current) {
        let mut ops = parse_rich_text_checked(text).map_err(Error::Validation)?;
        keep_reminder_ids(old, &mut ops);
        if !replace_all {
            refuse_to_drop_inline_objects(block_id, old, &ops)?;
        }
        mentions.resolve(&mut ops, Some(block_id)).await?;
        written = Some(ops);
    }
    let change = set_block_text_as(&open.doc, block_id, text, written, checked)?;
    let bytes = open.push(ctx).await?;
    if text.is_some_and(|t| !t.is_empty()) {
        ops::mark_row_body_filled(ctx, &open.ws, path).await?;
    }
    if let Some((_, old)) = &current {
        mentions.forget_people_in(old);
    }
    let mut out = json!({
        "view_id": open.id, "block_id": block_id, "type": change.ty,
        "text_changed": text.is_some(), "checked": change.checked, "update_bytes": bytes,
    });
    if ops::row_id_of(path)?.is_none() {
        if let Some(warning) = mentions
            .tell_the_people_or_warn(Some(block_id), notify)
            .await
        {
            out["warning"] = json!(warning);
        }
    }
    Ok(out)
}

pub async fn move_to(ctx: &Ctx, path: &str, block_id: &str, place: &Place) -> Result<Value> {
    let mut open = ops::OpenDoc::to_change(ctx, path).await?;
    let (moved, bytes) = match plan_move(&open.doc, block_id, place)? {
        Planned::AlreadyThere(moved) => (moved, 0),
        Planned::Go(plan) => {
            take_out(&open.doc, &plan)?;
            let bytes = match open.push_step(ctx).await {
                Ok(out) => out + put_back_and_push(ctx, &mut open, &plan).await?,
                Err(error) => put_back_after_unsure_take_out(ctx, &mut open, &plan, error).await?,
            };
            if let Err(error) = untangle_after_push(ctx, &open, &plan).await {
                eprintln!(
                    "warning: {}",
                    term_safe_line(&format!(
                        "Block {} was moved, but appf could not read the page again to check that it is listed once: {error}",
                        plan.root
                    ))
                );
            }
            (plan.moved(), bytes)
        }
    };
    let ids: serde_json::Map<String, Value> = moved
        .ids
        .into_iter()
        .map(|(old, new)| (old, Value::String(new)))
        .collect();
    Ok(json!({
        "view_id": open.id, "moved": moved.changed, "old_block_id": block_id,
        "block_id": moved.block_id, "parent": moved.parent, "index": moved.index,
        "ids": ids, "update_bytes": bytes,
    }))
}

async fn put_back_and_push(ctx: &Ctx, open: &mut ops::OpenDoc, plan: &MovePlan) -> Result<usize> {
    put_back(&open.doc, plan)?;
    let first = match open.push_step(ctx).await {
        Ok(bytes) => return Ok(bytes),
        Err(error) => error,
    };
    let fresh = open
        .again(ctx)
        .await
        .map_err(|_| not_put_back(plan, &first))?;
    if is_in_document(&fresh.doc, &plan.root) {
        return Ok(0);
    }
    put_back(&fresh.doc, plan).map_err(|_| not_put_back(plan, &first))?;
    fresh
        .push(ctx)
        .await
        .map_err(|_| not_put_back(plan, &first))
}

async fn put_back_after_unsure_take_out(
    ctx: &Ctx,
    open: &mut ops::OpenDoc,
    plan: &MovePlan,
    error: Error,
) -> Result<usize> {
    let fresh = open
        .again(ctx)
        .await
        .map_err(|_| maybe_not_put_back(plan, &error))?;
    if is_in_document(&fresh.doc, &plan.root) {
        return Err(error);
    }
    *open = fresh;
    put_back_and_push(ctx, open, plan).await
}

fn is_in_document(doc: &Doc, id: &str) -> bool {
    parts(doc).is_ok_and(|p| matches!(p.blocks.get(&doc.transact(), id), Some(Out::YMap(_))))
}

fn not_put_back(plan: &MovePlan, error: &Error) -> Error {
    Error::Other(format!(
        "Block {} was taken out of its old place, but the server did not take it at the new place, so it is missing from the page now. The text of each block is still stored in the page. These are the blocks that are missing, to add back by hand: {}. The server said: {error}",
        plan.root,
        missing_blocks(plan)
    ))
}

fn maybe_not_put_back(plan: &MovePlan, error: &Error) -> Error {
    Error::Other(format!(
        "Block {} may have been taken out of its old place: the server answered with an error, and appf could not read the page again to see. Look with `appf doc blocks <PATH> --all`. If the block is missing, the text of each block is still stored in the page, and these are the blocks to add back by hand: {}. The server said: {error}",
        plan.root,
        missing_blocks(plan)
    ))
}

fn missing_blocks(plan: &MovePlan) -> Value {
    let blocks: Vec<Value> = plan
        .blocks
        .iter()
        .map(|(_, fields)| {
            Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| {
                        let mut raw = String::new();
                        value.to_json(&mut raw);
                        (
                            key.clone(),
                            serde_json::from_str(&raw).unwrap_or(Value::Null),
                        )
                    })
                    .collect(),
            )
        })
        .collect();
    Value::Array(blocks)
}

async fn untangle_after_push(ctx: &Ctx, open: &ops::OpenDoc, plan: &MovePlan) -> Result<()> {
    let fresh = open.again(ctx).await?;
    if untangle_move(&fresh.doc, plan)? {
        fresh.push(ctx).await?;
    }
    Ok(())
}

pub async fn blocks_all(ctx: &Ctx, path: &str) -> Result<Value> {
    ops::block_listing(ctx, path, |document| {
        edit::all_blocks(document)
            .into_iter()
            .map(|r| {
                with_runs(
                    json!({
                        "index": r.index, "depth": r.depth, "id": r.id, "type": r.ty,
                        "parent": r.parent, "preview": r.preview,
                    }),
                    &r.text,
                )
            })
            .collect()
    })
    .await
}

#[derive(Debug, Args)]
pub struct SetTextArgs {
    #[arg(help = "Space/Page path, document id, or row:<ROW_ID>")]
    path: String,
    #[arg(
        allow_hyphen_values = true,
        help = "Block id, as `appf doc blocks --all` shows it"
    )]
    block_id: String,
    #[arg(
        allow_hyphen_values = true,
        help = "The new text, one line. Markdown marks such as **bold** and [a link](https://...) work. Left out or `-`: read standard input"
    )]
    text: Option<String>,
    #[arg(long, value_name = "true|false", action = clap::ArgAction::Set, help = "To-do block: tick or untick the box. With no TEXT, only the box changes")]
    checked: Option<bool>,
    #[arg(
        long,
        help = "Replace the text also when the new text drops a mention or a formula that the block holds, when the block holds one that set-text cannot write, such as a link to a database row, or when the text has comments on it. They are dropped"
    )]
    replace_all: bool,
    #[arg(long, help = crate::NOTIFY_HELP)]
    notify: bool,
}

impl SetTextArgs {
    fn new_text(&self) -> Result<Option<String>> {
        match (self.text.as_deref(), self.checked) {
            (Some("-"), _) | (None, None) => {
                if std::io::stdin().is_terminal() {
                    return Err(Error::Validation(
                        "No text. Give TEXT, or pipe the text in.".into(),
                    ));
                }
                let text = read_text_from(std::io::stdin())?;
                let text = text.strip_suffix('\n').unwrap_or(&text);
                Ok(Some(text.strip_suffix('\r').unwrap_or(text).to_string()))
            }
            (Some(text), _) => Ok(Some(text.to_string())),
            (None, Some(_)) => Ok(None),
        }
    }
}

pub async fn run_set_text(ctx: &Ctx, args: SetTextArgs) -> Result<()> {
    let text = args.new_text()?;
    let change = NewText {
        text: text.as_deref(),
        checked: args.checked,
        replace_all: args.replace_all,
        notify: args.notify,
    };
    let out = set_text_and_tell(ctx, &args.path, &args.block_id, &change).await?;
    if ctx.json {
        print_json(&out);
        return Ok(());
    }
    let mut what = Vec::new();
    if text.is_some() {
        what.push("text".to_string());
    }
    if let Some(checked) = args.checked {
        what.push(format!("checked = {checked}"));
    }
    println!(
        "{}",
        term_safe_line(&format!(
            "Changed {} block {}: {}",
            out.get("type").and_then(Value::as_str).unwrap_or(""),
            args.block_id,
            what.join(", ")
        ))
    );
    Ok(())
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("place").required(true).multiple(false).args(["before", "after", "into", "top", "bottom"])))]
pub struct MoveArgs {
    #[arg(help = "Space/Page path, document id, or row:<ROW_ID>")]
    path: String,
    #[arg(
        allow_hyphen_values = true,
        help = "Id of the block to move, as `appf doc blocks --all` shows it"
    )]
    block_id: String,
    #[arg(
        long,
        value_name = "BLOCK_ID",
        allow_hyphen_values = true,
        help = "Put it just before this block, at the same level"
    )]
    before: Option<String>,
    #[arg(
        long,
        value_name = "BLOCK_ID",
        allow_hyphen_values = true,
        help = "Put it just after this block, at the same level"
    )]
    after: Option<String>,
    #[arg(
        long,
        value_name = "BLOCK_ID",
        allow_hyphen_values = true,
        help = "Put it inside this block, as its last child"
    )]
    into: Option<String>,
    #[arg(long, help = "Put it at the top of the page")]
    top: bool,
    #[arg(long, help = "Put it at the bottom of the page")]
    bottom: bool,
}

impl MoveArgs {
    fn place(&self) -> Result<Place> {
        match (&self.before, &self.after, &self.into, self.top, self.bottom) {
            (Some(id), None, None, false, false) => Ok(Place::Before(id.clone())),
            (None, Some(id), None, false, false) => Ok(Place::After(id.clone())),
            (None, None, Some(id), false, false) => Ok(Place::Into(id.clone())),
            (None, None, None, true, false) => Ok(Place::Top),
            (None, None, None, false, true) => Ok(Place::Bottom),
            _ => Err(Error::Validation(
                "Give exactly one of --before, --after, --into, --top and --bottom.".into(),
            )),
        }
    }
}

pub async fn run_move(ctx: &Ctx, args: MoveArgs) -> Result<()> {
    let out = move_to(ctx, &args.path, &args.block_id, &args.place()?).await?;
    if ctx.json {
        print_json(&out);
        return Ok(());
    }
    let s = |k: &str| out.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let index = out.get("index").and_then(Value::as_u64).unwrap_or(0);
    if out.get("moved").and_then(Value::as_bool) != Some(true) {
        println!(
            "{}",
            term_safe_line(&format!(
                "Block {} is already there (index {index} of {}). Nothing was changed.",
                args.block_id,
                s("parent")
            ))
        );
        return Ok(());
    }
    let inside = out
        .get("ids")
        .and_then(Value::as_object)
        .map_or(0, |ids| ids.len().saturating_sub(1));
    let tail = match inside {
        0 => String::new(),
        n => format!(", and so do the {n} block(s) inside it"),
    };
    println!(
        "{}",
        term_safe_line(&format!(
            "Moved block {} to index {index} of {}. It keeps its id{tail}, so links, mentions and comments still find it.",
            s("block_id"),
            s("parent")
        ))
    );
    Ok(())
}

pub async fn run_blocks_all(ctx: &Ctx, path: &str) -> Result<()> {
    let out = blocks_all(ctx, path).await?;
    if ctx.json {
        print_json(&out);
        return Ok(());
    }
    print_block_table(&out, &["#", "BLOCK ID", "TYPE", "INSIDE", "PREVIEW"], |b| {
        let s = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let n = |k: &str| b.get(k).and_then(Value::as_u64).unwrap_or(0);
        let indent = "  ".repeat(n("depth").min(40) as usize);
        vec![
            n("index").to_string(),
            format!("{indent}{}", s("id")),
            s("type"),
            s("parent"),
            s("preview"),
        ]
    });
    Ok(())
}

pub(crate) fn print_block_table(
    out: &Value,
    headers: &[&str],
    row: impl Fn(&Value) -> Vec<String>,
) {
    let blocks = out.get("blocks").and_then(Value::as_array);
    let rows: Vec<Vec<String>> = blocks.into_iter().flatten().map(row).collect();
    if rows.is_empty() {
        println!("(no blocks)");
    } else {
        print_table(headers, &rows);
    }
    if let Some(d) = out.get("dangling_ids").and_then(Value::as_array) {
        if !d.is_empty() {
            eprintln!("warning: {} child id(s) point at no block: {d:?}", d.len());
        }
    }
}
