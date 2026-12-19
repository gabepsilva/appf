use std::collections::HashSet;

use appf_core::collab::{refuse_nested_value, Document};
use appf_core::delta::DeltaOp;
use appf_core::{Error, Result};
use serde_json::Value;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, Transact,
};

pub(crate) fn ymap(out: Option<Out>, what: &str) -> Result<MapRef> {
    match out {
        Some(Out::YMap(map)) => Ok(map),
        _ => Err(Error::Other(format!(
            "The document has no {what} map. Is this a document page?"
        ))),
    }
}

pub(crate) fn map_str(map: &MapRef, txn: &impl ReadTxn, key: &str) -> Option<String> {
    match map.get(txn, key) {
        Some(Out::Any(Any::String(s))) => Some(s.to_string()),
        _ => None,
    }
}

pub(crate) fn block_id(out: Out) -> Option<String> {
    match out {
        Out::Any(Any::String(s)) => Some(s.to_string()),
        Out::Any(any) => Some(any.to_string()),
        _ => None,
    }
}

pub(crate) struct Parts {
    pub(crate) page_id: String,
    pub(crate) blocks: MapRef,
    pub(crate) meta: MapRef,
    pub(crate) children_map: MapRef,
    pub(crate) text_map: Option<MapRef>,
    pub(crate) root: ArrayRef,
}

pub(crate) fn parts(doc: &Doc) -> Result<Parts> {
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

pub fn new_block_id() -> String {
    let simple = uuid::Uuid::new_v4().simple().to_string();
    simple[..10].to_string()
}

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

pub fn remove_blocks(doc: &Doc, ids: &[String]) -> Result<Vec<String>> {
    let p = parts(doc)?;
    let mut detach: Vec<(ArrayRef, String)> = Vec::new();
    let mut drop_blocks: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::from([p.page_id.clone()]);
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
                    .any(|o| block_id(o).as_deref() == Some(id.as_str()))
                    .then_some(array),
                _ => None,
            });
            if let Some(array) = holder {
                detach.push((array, id.clone()));
            }
            let mut stack = Vec::new();
            if seen.insert(id.clone()) {
                stack.push(id.clone());
            }
            while let Some(bid) = stack.pop() {
                let Some(Out::YMap(block)) = p.blocks.get(&txn, &bid) else {
                    continue;
                };
                let children_key = map_str(&block, &txn, "children");
                let external_id = map_str(&block, &txn, "external_id");
                refuse_nested_value(&Out::YMap(block), &txn, &format!("Block {bid}"))?;
                if let Some(key) = &children_key {
                    let list = p.children_map.get(&txn, key);
                    if let Some(list) = &list {
                        let what = format!("The child list {key} of block {bid}");
                        refuse_nested_value(list, &txn, &what)?;
                    }
                    if let Some(Out::YArray(kids)) = list {
                        stack.extend(
                            kids.iter(&txn)
                                .filter_map(block_id)
                                .filter(|kid| seen.insert(kid.clone())),
                        );
                    }
                }
                if let (Some(texts), Some(key)) = (&p.text_map, &external_id) {
                    if let Some(text) = texts.get(&txn, key) {
                        let what = format!("The text {key} of block {bid}");
                        refuse_nested_value(&text, &txn, &what)?;
                    }
                }
                drop_blocks.push((bid, children_key, external_id));
            }
        }
    }

    let mut txn = doc.transact_mut();
    for (array, id) in &detach {
        while let Some(i) = array
            .iter(&txn)
            .position(|o| block_id(o).as_deref() == Some(id.as_str()))
        {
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

#[derive(Debug, Clone, PartialEq)]
pub struct BlockRow {
    pub index: usize,
    pub id: String,
    pub ty: String,
    pub preview: String,
    pub text: Vec<DeltaOp>,
}

pub fn top_level_blocks(document: &Document) -> Vec<BlockRow> {
    let root: &[String] = document
        .blocks
        .get(&document.page_id)
        .and_then(|b| document.children_map.get(b.children.as_str()))
        .map_or(&[], Vec::as_slice);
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
                text: block
                    .map(|b| runs_of(document, b).to_vec())
                    .unwrap_or_default(),
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct TreeRow {
    pub depth: usize,
    pub index: usize,
    pub id: String,
    pub ty: String,
    pub parent: String,
    pub preview: String,
    pub text: Vec<DeltaOp>,
}

pub fn all_blocks(document: &Document) -> Vec<TreeRow> {
    let kids_of = |id: &str| -> &[String] {
        document
            .blocks
            .get(id)
            .and_then(|b| document.children_map.get(b.children.as_str()))
            .map_or(&[], Vec::as_slice)
    };
    let mut seen: HashSet<&str> = HashSet::from([document.page_id.as_str()]);
    let mut rows = Vec::new();
    let mut stack: Vec<(usize, usize, &str, &str)> = kids_of(&document.page_id)
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| (0, index, id.as_str(), document.page_id.as_str()))
        .collect();
    while let Some((depth, index, id, parent)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let block = document.blocks.get(id);
        rows.push(TreeRow {
            depth,
            index,
            id: id.to_string(),
            ty: block.map_or("(missing)", |b| b.ty.as_str()).to_string(),
            parent: parent.to_string(),
            preview: block.map(|b| preview_of(document, b)).unwrap_or_default(),
            text: block
                .map(|b| runs_of(document, b).to_vec())
                .unwrap_or_default(),
        });
        stack.extend(
            kids_of(id)
                .iter()
                .enumerate()
                .rev()
                .map(|(i, kid)| (depth + 1, i, kid.as_str(), id)),
        );
    }
    rows
}

fn runs_of<'a>(document: &'a Document, block: &appf_core::collab::BlockEntry) -> &'a [DeltaOp] {
    block
        .external_id
        .as_deref()
        .and_then(|ext| document.text_map.get(ext))
        .map_or(&[], Vec::as_slice)
}

fn preview_of(document: &Document, block: &appf_core::collab::BlockEntry) -> String {
    let mut text: String = runs_of(document, block)
        .iter()
        .map(|op| op.insert.as_str())
        .collect();
    if text.trim().is_empty() {
        for key in ["name", "url", "formula", "caption"] {
            if let Some(s) = block
                .data
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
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
