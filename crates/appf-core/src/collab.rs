use std::collections::HashMap;

use serde_json::{json, Value};
use yrs::types::text::YChange;
use yrs::types::Attrs;
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, Map, Number, Out, ReadTxn, Text, Transact, Update};

use crate::delta::DeltaOp;
use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub page_id: String,
    pub blocks: HashMap<String, BlockEntry>,
    pub children_map: HashMap<String, Vec<String>>,
    pub text_map: HashMap<String, Vec<DeltaOp>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockEntry {
    pub ty: String,
    pub data: Value,
    pub children: String,
    pub external_id: Option<String>,
}

pub fn decode_document(encoded_collab: &[u8]) -> Result<Document> {
    let doc = Doc::new();
    let update = Update::decode_v1(encoded_collab)
        .map_err(|e| Error::Other(format!("invalid yjs update: {e}")))?;
    doc.transact_mut()
        .apply_update(update)
        .map_err(|e| Error::Other(format!("failed to apply yjs update: {e}")))?;
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let document = match root.get(&txn, "document") {
        Some(Out::YMap(map)) => map,
        other => {
            return Err(Error::Other(format!(
                "collab is missing the data/document map (found {other:?})"
            )))
        }
    };

    let page_id = map_string(&document, &txn, "page_id")
        .ok_or_else(|| Error::Other("collab document is missing page_id".into()))?;

    let mut blocks = HashMap::new();
    if let Some(Out::YMap(blocks_map)) = document.get(&txn, "blocks") {
        for (block_id, out) in blocks_map.iter(&txn) {
            let Out::YMap(block) = out else {
                continue;
            };
            let data = match block.get(&txn, "data") {
                Some(Out::Any(Any::String(raw))) if !raw.is_empty() => {
                    serde_json::from_str(&raw).unwrap_or_else(|_| json!({}))
                }
                _ => json!({}),
            };
            blocks.insert(
                block_id.to_string(),
                BlockEntry {
                    ty: map_string(&block, &txn, "ty").unwrap_or_default(),
                    data,
                    children: map_string(&block, &txn, "children").unwrap_or_default(),
                    external_id: map_string(&block, &txn, "external_id"),
                },
            );
        }
    }

    let meta = match document.get(&txn, "meta") {
        Some(Out::YMap(map)) => map,
        other => {
            return Err(Error::Other(format!(
                "collab document is missing the meta map (found {other:?})"
            )))
        }
    };

    let mut children_map = HashMap::new();
    if let Some(Out::YMap(cm)) = meta.get(&txn, "children_map") {
        for (key, out) in cm.iter(&txn) {
            let ids = match out {
                Out::YArray(array) => array.iter(&txn).map(|v| v.to_string(&txn)).collect(),
                Out::Any(Any::Array(vals)) => vals.iter().map(ToString::to_string).collect(),
                _ => Vec::new(),
            };
            children_map.insert(key.to_string(), ids);
        }
    }

    let mut text_map = HashMap::new();
    if let Some(Out::YMap(tm)) = meta.get(&txn, "text_map") {
        for (text_id, out) in tm.iter(&txn) {
            let ops = match out {
                Out::YText(text) => text
                    .diff(&txn, YChange::identity)
                    .into_iter()
                    .map(|d| {
                        let insert = match d.insert {
                            Out::Any(Any::String(s)) => s.to_string(),
                            other => other.to_string(&txn),
                        };
                        let attributes = d
                            .attributes
                            .filter(|attrs| !attrs.is_empty())
                            .map(|attrs| attrs_to_json(&attrs));
                        DeltaOp { insert, attributes }
                    })
                    .collect(),
                Out::Any(Any::String(s)) if !s.is_empty() => vec![DeltaOp::plain(s.as_ref())],
                Out::Any(Any::Null | Any::Undefined | Any::String(_)) => Vec::new(),
                Out::Any(any) => vec![DeltaOp::plain(any.to_string())],
                other => vec![DeltaOp::plain(other.to_string(&txn))],
            };
            text_map.insert(text_id.to_string(), ops);
        }
    }

    Ok(Document {
        page_id,
        blocks,
        children_map,
        text_map,
    })
}

fn map_string(map: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> Option<String> {
    match map.get(txn, key) {
        Some(Out::Any(Any::String(s))) => Some(s.to_string()),
        _ => None,
    }
}

fn attrs_to_json(attrs: &Attrs) -> serde_json::Map<String, Value> {
    attrs
        .iter()
        .map(|(k, v)| (k.to_string(), any_to_json(v)))
        .collect()
}

fn any_to_json(any: &Any) -> Value {
    match any {
        Any::Null | Any::Undefined => Value::Null,
        Any::Bool(b) => (*b).into(),
        Any::Number(Number::Int(i)) => (*i).into(),
        Any::Number(Number::Float(f)) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        Any::String(s) => s.as_ref().into(),
        Any::Buffer(bytes) => Value::Array(bytes.iter().map(|b| Value::from(*b)).collect()),
        Any::Array(items) => items.iter().map(any_to_json).collect(),
        Any::Map(map) => map
            .iter()
            .map(|(k, v)| (k.clone(), any_to_json(v)))
            .collect(),
    }
}
