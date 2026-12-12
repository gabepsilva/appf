use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};
use yrs::block::ClientID;
use yrs::branch::{Branch, BranchPtr};
use yrs::encoding::read::{Cursor, Error as ReadError, Read};
use yrs::types::text::YChange;
use yrs::types::{Attrs, TypeRef};
use yrs::updates::decoder::{Decode, Decoder, DecoderV1};
use yrs::{
    Any, Array, ArrayRef, Doc, GetString, Map, MapRef, Number, Out, ReadTxn, Text, TextRef,
    Transact, Update, ID,
};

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

pub const MAX_DOC_STATE_BYTES: usize = 64 * 1024 * 1024;

pub const MAX_VALUE_NESTING: usize = 128;

pub const MAX_SHARED_TYPES: usize = 250_000;

pub const IN_THE_APP: &str = "in the AppFlowy app";

const MEGABYTE: usize = 1024 * 1024;

const DECODE_STACK_BYTES: usize = 256 * 1024 * 1024;

const STACK_BYTES_PER_SHARED_TYPE: usize = 4096;

struct GuardedDecoder<'a> {
    inner: DecoderV1<'a>,
    shared_types: usize,
}

fn check_value_nesting(bytes: &[u8]) -> std::result::Result<(), ReadError> {
    let mut cursor = Cursor::new(bytes);
    let mut open: Vec<(usize, bool)> = Vec::new();
    loop {
        if matches!(open.last(), Some((_, true))) && cursor.read_string().is_err() {
            return Ok(());
        }
        let Ok(tag) = cursor.read_u8() else {
            return Ok(());
        };
        let readable = match tag {
            120 | 121 | 126 | 127 => true,
            125 => cursor.read_var::<i64>().is_ok(),
            124 => cursor.read_f32().is_ok(),
            123 => cursor.read_f64().is_ok(),
            122 => cursor.read_i64().is_ok(),
            119 => cursor.read_string().is_ok(),
            116 => cursor.read_buf().is_ok(),
            117 | 118 => match cursor.read_var::<usize>() {
                Ok(0) => true,
                Ok(len) => {
                    if open.len() >= MAX_VALUE_NESTING {
                        return Err(ReadError::Custom(format!(
                            "a value is nested deeper than {MAX_VALUE_NESTING} levels, more than appf reads. Open and edit it {IN_THE_APP}."
                        )));
                    }
                    open.push((len, tag == 118));
                    continue;
                }
                Err(_) => false,
            },
            _ => false,
        };
        if !readable {
            return Ok(());
        }
        loop {
            let Some((left, _)) = open.last_mut() else {
                return Ok(());
            };
            *left -= 1;
            if *left > 0 {
                break;
            }
            open.pop();
        }
    }
}

impl Read for GuardedDecoder<'_> {
    fn read_exact(&mut self, len: usize) -> std::result::Result<&[u8], ReadError> {
        self.inner.read_exact(len)
    }

    fn read_u8(&mut self) -> std::result::Result<u8, ReadError> {
        self.inner.read_u8()
    }
}

impl Decoder for GuardedDecoder<'_> {
    fn reset_ds_cur_val(&mut self) {
        self.inner.reset_ds_cur_val();
    }

    fn read_ds_clock(&mut self) -> std::result::Result<u32, ReadError> {
        self.inner.read_ds_clock()
    }

    fn read_ds_len(&mut self) -> std::result::Result<u32, ReadError> {
        self.inner.read_ds_len()
    }

    fn read_left_id(&mut self) -> std::result::Result<ID, ReadError> {
        self.inner.read_left_id()
    }

    fn read_right_id(&mut self) -> std::result::Result<ID, ReadError> {
        self.inner.read_right_id()
    }

    fn read_client(&mut self) -> std::result::Result<ClientID, ReadError> {
        self.inner.read_client()
    }

    fn read_info(&mut self) -> std::result::Result<u8, ReadError> {
        self.inner.read_info()
    }

    fn read_parent_info(&mut self) -> std::result::Result<bool, ReadError> {
        self.inner.read_parent_info()
    }

    fn read_type_ref(&mut self) -> std::result::Result<u8, ReadError> {
        self.shared_types += 1;
        if self.shared_types > MAX_SHARED_TYPES {
            return Err(ReadError::Custom(format!(
                "it holds more than the {MAX_SHARED_TYPES} shared types appf accepts. Open it {IN_THE_APP}; a large page can be split into smaller pages there."
            )));
        }
        self.inner.read_type_ref()
    }

    fn read_len(&mut self) -> std::result::Result<u32, ReadError> {
        self.inner.read_len()
    }

    fn read_any(&mut self) -> std::result::Result<Any, ReadError> {
        check_value_nesting(self.inner.read_to_end()?)?;
        self.inner.read_any()
    }

    fn read_json(&mut self) -> std::result::Result<Any, ReadError> {
        self.inner.read_json()
    }

    fn read_key(&mut self) -> std::result::Result<Arc<str>, ReadError> {
        self.inner.read_key()
    }

    fn read_to_end(&mut self) -> std::result::Result<&[u8], ReadError> {
        self.inner.read_to_end()
    }
}

pub(crate) fn on_decode_thread<T: Send>(work: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    on_thread_with_stack(DECODE_STACK_BYTES, work)
}

fn on_thread_with_stack<T: Send>(
    stack_bytes: usize,
    work: impl FnOnce() -> Result<T> + Send,
) -> Result<T> {
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .name("collab-decode".into())
            .stack_size(stack_bytes)
            .spawn_scoped(scope, work)
            .map_err(|e| {
                Error::Other(format!(
                    "could not start the thread that decodes the collab: {e}"
                ))
            })?;
        handle.join().unwrap_or_else(|_| {
            Err(Error::Other(
                "the collab from the server could not be decoded.".into(),
            ))
        })
    })
}

fn decode_update(doc_state: &[u8], whose: &str) -> Result<(Update, usize)> {
    let mut decoder = GuardedDecoder {
        inner: DecoderV1::from(doc_state),
        shared_types: 0,
    };
    let update = Update::decode(&mut decoder)
        .map_err(|e| Error::Other(format!("invalid yjs update{whose}: {e}")))?;
    Ok((update, decoder.shared_types))
}

fn branch_within(out: &Out) -> Option<BranchPtr> {
    match out {
        Out::YText(text) => Some(branch_of(text)),
        Out::YArray(array) => Some(branch_of(array)),
        Out::YMap(map) => Some(branch_of(map)),
        Out::YXmlElement(element) => Some(branch_of(element)),
        Out::YXmlFragment(fragment) => Some(branch_of(fragment)),
        Out::YXmlText(text) => Some(branch_of(text)),
        Out::UndefinedRef(branch) => Some(*branch),
        _ => None,
    }
}

fn reads_its_list_as_text(branch: BranchPtr, txn: &impl ReadTxn) -> bool {
    match branch.type_ref() {
        TypeRef::Text | TypeRef::XmlText => true,
        TypeRef::Undefined => MapRef::from(branch).len(txn) == 0,
        _ => false,
    }
}

fn list_holds_text_outside_ascii(branch: BranchPtr, txn: &impl ReadTxn) -> bool {
    !TextRef::from(branch).get_string(txn).is_ascii()
}

fn refuse_text_content_no_list_can_iterate(doc: &Doc, whose: &str) -> Result<()> {
    let txn = doc.transact();
    let mut open: Vec<BranchPtr> = txn
        .root_refs()
        .filter_map(|(_, root)| branch_within(&root))
        .collect();
    while let Some(branch) = open.pop() {
        if reads_its_list_as_text(branch, &txn) {
            let pieces = TextRef::from(branch).diff(&txn, YChange::identity);
            open.extend(
                pieces
                    .iter()
                    .filter_map(|piece| branch_within(&piece.insert)),
            );
        } else {
            if list_holds_text_outside_ascii(branch, &txn) {
                return Err(Error::Validation(format!(
                    "the collab{whose} holds text content where list values belong, with characters outside ASCII, and appf refuses it because reading such a list would never end. Open and edit it {IN_THE_APP}."
                )));
            }
            open.extend(
                ArrayRef::from(branch)
                    .iter(&txn)
                    .filter_map(|listed| branch_within(&listed)),
            );
        }
        open.extend(
            MapRef::from(branch)
                .iter(&txn)
                .filter_map(|(_, value)| branch_within(&value)),
        );
    }
    Ok(())
}

fn apply_to_new_doc(update: Update, whose: &str) -> Result<Doc> {
    let doc = Doc::new();
    doc.transact_mut()
        .apply_update(update)
        .map_err(|e| Error::Other(format!("failed to apply yjs update{whose}: {e}")))?;
    refuse_text_content_no_list_can_iterate(&doc, whose)?;
    Ok(doc)
}

fn megabytes_rounded_up(bytes: usize) -> f64 {
    (bytes as f64 * 10.0 / MEGABYTE as f64).ceil() / 10.0
}

pub(crate) fn doc_from_state(doc_state: &[u8], whose: &str) -> Result<Doc> {
    if doc_state.len() > MAX_DOC_STATE_BYTES {
        return Err(Error::Other(format!(
            "the collab{whose} is {:.1} MB, more than the {} MB appf reads. Open it {IN_THE_APP}; a page that is too large can be split into smaller pages there.",
            megabytes_rounded_up(doc_state.len()),
            MAX_DOC_STATE_BYTES / MEGABYTE
        )));
    }
    let (update, shared_types) = decode_update(doc_state, whose)?;
    let stack_bytes = shared_types * STACK_BYTES_PER_SHARED_TYPE;
    if stack_bytes <= DECODE_STACK_BYTES {
        return apply_to_new_doc(update, whose);
    }
    drop(update);
    on_thread_with_stack(stack_bytes, || {
        let (update, _) = decode_update(doc_state, whose)?;
        apply_to_new_doc(update, whose)
    })
}

pub(crate) fn plain_string(out: Out) -> String {
    match out {
        Out::Any(Any::String(s)) => s.to_string(),
        Out::Any(any) => any.to_string(),
        _ => String::new(),
    }
}

pub fn is_shared_type(out: &Out) -> bool {
    !matches!(out, Out::Any(_))
}

fn branch_of(shared: &impl AsRef<Branch>) -> BranchPtr {
    BranchPtr::from(shared.as_ref())
}

fn list_holds_more_than_plain_values(branch: BranchPtr, txn: &impl ReadTxn) -> bool {
    list_holds_text_outside_ascii(branch, txn)
        || ArrayRef::from(branch)
            .iter(txn)
            .any(|item| is_shared_type(&item))
}

pub fn holds_shared_type(out: &Out, txn: &impl ReadTxn) -> bool {
    let (branch, listed) = match out {
        Out::Any(_) => return false,
        Out::YMap(map) => {
            let branch = branch_of(map);
            (branch, list_holds_more_than_plain_values(branch, txn))
        }
        Out::YArray(array) => {
            let branch = branch_of(array);
            (branch, list_holds_more_than_plain_values(branch, txn))
        }
        Out::YText(text) => (
            branch_of(text),
            text.diff(txn, YChange::identity)
                .iter()
                .any(|piece| is_shared_type(&piece.insert)),
        ),
        _ => return true,
    };
    listed
        || MapRef::from(branch)
            .iter(txn)
            .any(|(_, value)| is_shared_type(&value))
}

pub fn refuse_nested_value(out: &Out, txn: &impl ReadTxn, what: &str) -> Result<()> {
    if holds_shared_type(out, txn) {
        return Err(Error::Validation(format!(
            "{what} holds a nested value where a plain one belongs, and appf does not delete or overwrite such a value (no changes were written). Make this change {IN_THE_APP}."
        )));
    }
    Ok(())
}

pub fn decode_document(encoded_collab: &[u8]) -> Result<Document> {
    on_decode_thread(|| read_document(encoded_collab))
}

fn read_document(encoded_collab: &[u8]) -> Result<Document> {
    let doc = doc_from_state(encoded_collab, "")?;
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
                Out::YArray(array) => array.iter(&txn).map(plain_string).collect(),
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
                        let insert = plain_string(d.insert);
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
                _ => Vec::new(),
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
