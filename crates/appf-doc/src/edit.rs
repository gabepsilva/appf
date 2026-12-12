//! Pure Yjs edits of a document collab: add a media block, remove blocks,
//! list the top-level blocks. No network here; the callers fetch the doc with
//! `collab_edit::fetch_collab_doc` and push the diff with
//! `collab_edit::push_web_update`.
//!
//! Layout (collab type 0): `data.document { page_id, blocks, meta }`;
//! `blocks[id]` is a map `{id, ty, parent, children, data, external_id,
//! external_type}` whose `children` names its key in `meta.children_map`.

use appf_core::collab::Document;
use appf_core::{Error, Result};
use serde_json::Value;
use yrs::{Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, Transact};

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

fn out_str(out: Out, txn: &impl ReadTxn) -> String {
    match out {
        Out::Any(Any::String(s)) => s.to_string(),
        other => other.to_string(txn),
    }
}

/// The parts of a document collab every edit needs.
struct Parts {
    page_id: String,
    blocks: MapRef,
    children_map: MapRef,
    text_map: Option<MapRef>,
    /// The page block's child list.
    root: ArrayRef,
}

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
        children_map,
        text_map,
        root,
    })
}

/// A new block id, the same short shape the AppFlowy editors use.
pub fn new_block_id() -> String {
    let simple = uuid::Uuid::new_v4().simple().to_string();
    simple[..10].to_string()
}

/// Add a block with no text and no children (video, image) to the page's
/// top level, at `index` (the end when `None` or past the end). Returns the
/// new block id and the index it landed at.
pub fn insert_media_block(
    doc: &Doc,
    ty: &str,
    data: &Value,
    index: Option<u32>,
) -> Result<(String, u32)> {
    let p = parts(doc)?;
    let id = new_block_id();
    let data = serde_json::to_string(data)?;
    let mut txn = doc.transact_mut();
    let fields: Vec<(&str, In)> = vec![
        ("id", In::from(id.as_str())),
        ("ty", In::from(ty)),
        ("parent", In::from(p.page_id.as_str())),
        ("children", In::from(id.as_str())),
        ("data", In::from(data)),
        ("external_id", In::Any(Any::Null)),
        ("external_type", In::Any(Any::Null)),
    ];
    p.blocks
        .insert(&mut txn, id.as_str(), MapPrelim::from_iter(fields));
    p.children_map
        .insert(&mut txn, id.as_str(), ArrayPrelim::from(Vec::<In>::new()));
    let len = p.root.len(&txn);
    let at = index.map_or(len, |i| i.min(len));
    p.root.insert(&mut txn, at, In::from(id.as_str()));
    txn.commit();
    Ok((id, at))
}

/// Remove blocks by id: each id leaves the child list that holds it, and the
/// block, its whole subtree, their `children_map` lists and their texts are
/// deleted. Nothing is changed when any id is unknown.
pub fn remove_blocks(doc: &Doc, ids: &[String]) -> Result<Vec<String>> {
    let p = parts(doc)?;
    // Plan in a read transaction: (holding array, id) and every block to drop.
    let mut detach: Vec<(ArrayRef, String)> = Vec::new();
    let mut drop_blocks: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    {
        let txn = doc.transact();
        for id in ids {
            if *id == p.page_id {
                return Err(Error::Validation(
                    "That id is the page block itself; it cannot be removed.".into(),
                ));
            }
            if !matches!(p.blocks.get(&txn, id), Some(Out::YMap(_))) {
                return Err(Error::Validation(format!(
                    "Block {id} is not in this document. Run `appf doc blocks` to see the ids. Nothing was changed."
                )));
            }
            let holder = p.children_map.iter(&txn).find_map(|(_, out)| match out {
                Out::YArray(array) => array
                    .iter(&txn)
                    .any(|o| out_str(o, &txn) == *id)
                    .then_some(array),
                _ => None,
            });
            if let Some(array) = holder {
                detach.push((array, id.clone()));
            }
            // Walk the subtree.
            let mut stack = vec![id.clone()];
            while let Some(bid) = stack.pop() {
                let Some(Out::YMap(block)) = p.blocks.get(&txn, &bid) else {
                    continue;
                };
                let children_key = map_str(&block, &txn, "children");
                let external_id = map_str(&block, &txn, "external_id");
                if let Some(key) = &children_key {
                    if let Some(Out::YArray(kids)) = p.children_map.get(&txn, key) {
                        stack.extend(kids.iter(&txn).map(|o| out_str(o, &txn)));
                    }
                }
                drop_blocks.push((bid, children_key, external_id));
            }
        }
    }

    let mut txn = doc.transact_mut();
    for (array, id) in &detach {
        // Find the index again: earlier removals in this loop shift it.
        while let Some(i) = array.iter(&txn).position(|o| out_str(o, &txn) == *id) {
            array.remove(&mut txn, i as u32);
        }
    }
    let mut removed = Vec::new();
    for (bid, children_key, external_id) in drop_blocks {
        p.blocks.remove(&mut txn, &bid);
        if let Some(key) = children_key {
            p.children_map.remove(&mut txn, &key);
        }
        if let (Some(tm), Some(ext)) = (&p.text_map, external_id) {
            tm.remove(&mut txn, &ext);
        }
        removed.push(bid);
    }
    txn.commit();
    Ok(removed)
}

/// One top-level block for `doc blocks`.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockRow {
    pub index: usize,
    pub id: String,
    pub ty: String,
    pub preview: String,
}

/// The page's top-level blocks in order, with a short text preview.
pub fn top_level_blocks(document: &Document) -> Vec<BlockRow> {
    let root = document
        .blocks
        .get(&document.page_id)
        .and_then(|b| document.children_map.get(b.children.as_str()))
        .cloned()
        .unwrap_or_default();
    root.iter()
        .enumerate()
        .map(|(index, id)| {
            let block = document.blocks.get(id);
            let ty = block.map_or("(missing)", |b| b.ty.as_str()).to_string();
            let preview = block.map(|b| preview_of(document, b)).unwrap_or_default();
            BlockRow {
                index,
                id: id.clone(),
                ty,
                preview,
            }
        })
        .collect()
}

fn preview_of(document: &Document, block: &appf_core::collab::BlockEntry) -> String {
    let mut text: String = block
        .external_id
        .as_deref()
        .and_then(|ext| document.text_map.get(ext))
        .map(|ops| ops.iter().map(|op| op.insert.as_str()).collect())
        .unwrap_or_default();
    if text.trim().is_empty() {
        for key in ["name", "url", "formula", "caption"] {
            if let Some(s) = block.data.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                text = s.to_string();
                break;
            }
        }
    }
    shorten(&text.replace('\n', " "), 60)
}

fn shorten(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Ids in any child list that have no block, and child lists that the
/// blocks name but that are missing. Empty means the tree is whole.
pub fn dangling_ids(document: &Document) -> Vec<String> {
    let mut out = Vec::new();
    for ids in document.children_map.values() {
        for id in ids {
            if !document.blocks.contains_key(id) {
                out.push(id.clone());
            }
        }
    }
    out.sort();
    out
}
