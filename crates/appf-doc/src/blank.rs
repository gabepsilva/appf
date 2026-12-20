use appf_core::Result;
use uuid::Uuid;
use yrs::{Array, Doc, Map, Out, Transact};

use crate::edit::{self, parts};
use crate::slash::is_empty_paragraph;

const ID_LETTERS: &[u8; 64] = b"_-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const ID_LENGTH: usize = 10;

pub fn first_paragraph_id(document_id: &str) -> String {
    let document = Uuid::parse_str(document_id)
        .unwrap_or_else(|_| Uuid::new_v5(&Uuid::NAMESPACE_OID, document_id.as_bytes()));
    Uuid::new_v5(&document, b"block")
        .as_bytes()
        .iter()
        .take(ID_LENGTH)
        .map(|byte| char::from(ID_LETTERS[usize::from(byte & 63)]))
        .collect()
}

pub fn blank_lines_of_a_page_with_nothing_else(doc: &Doc) -> Result<Vec<String>> {
    let p = parts(doc)?;
    let txn = doc.transact();
    let top: Option<Vec<String>> = p
        .root
        .iter(&txn)
        .map(|item| edit::block_id(item).filter(|id| is_empty_paragraph(&p, &txn, id)))
        .collect();
    Ok(top.unwrap_or_default())
}

pub fn blank_start(doc: &Doc, document_id: &str) -> Result<Option<String>> {
    let first = first_paragraph_id(document_id);
    let blank = blank_lines_of_a_page_with_nothing_else(doc)?;
    Ok((blank == [first.as_str()]).then_some(first))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlankState {
    Alone,
    AboveOtherBlocks(Vec<String>),
    NoLongerBlankOnTop,
}

pub fn blank_state(doc: &Doc, blanks: &[String]) -> Result<BlankState> {
    let p = parts(doc)?;
    let txn = doc.transact();
    let top: Vec<String> = p.root.iter(&txn).filter_map(edit::block_id).collect();
    let still_blank: Vec<String> = top
        .iter()
        .take_while(|id| blanks.contains(id) && is_empty_paragraph(&p, &txn, id))
        .cloned()
        .collect();
    if still_blank.is_empty() {
        return Ok(BlankState::NoLongerBlankOnTop);
    }
    let holds_other_blocks = top
        .iter()
        .any(|id| !blanks.contains(id) && matches!(p.blocks.get(&txn, id), Some(Out::YMap(_))));
    Ok(if holds_other_blocks {
        BlankState::AboveOtherBlocks(still_blank)
    } else {
        BlankState::Alone
    })
}
