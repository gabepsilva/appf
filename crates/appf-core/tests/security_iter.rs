use std::sync::mpsc;
use std::time::Duration;

use appf_core::collab::{decode_document, Document};
use appf_core::collab_edit::fetch_collab_doc;
use appf_core::delta::DeltaOp;
use appf_core::AppFlowyClient;
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::updates::decoder::Decode;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, BranchID, Doc, GetString, Map, MapPrelim, MapRef, Out,
    ReadTxn, StateVector, Text, Transact, Update, ID,
};

const WS: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const OBJECT: &str = "11111111-2222-4333-8444-555555555555";
const SOURCE_CLIENT: u64 = 1;
const HOSTILE_CLIENT: u64 = 2;
const STRING_CONTENT: u8 = 4;
const LIMIT: Duration = Duration::from_secs(10);
const TEXT_IN_A_LIST: &str = "holds text content where list values belong";
const ACCENTS: &str = "café à la crème";
const CHINESE: &str = "你好，世界";
const EMOJI: &str = "ok 😀👍🏽 done";

struct Parts {
    doc: Doc,
    blocks: MapRef,
    children: ArrayRef,
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

fn document_with_paragraph(text: &str, child_ids: &[&str]) -> Parts {
    let doc = Doc::with_client_id(SOURCE_CLIENT);
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = data.insert(&mut txn, "document", MapPrelim::default());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
    let page = blocks.insert(&mut txn, "page", MapPrelim::default());
    page.insert(&mut txn, "ty", "page");
    page.insert(&mut txn, "children", "c_page");
    let block = blocks.insert(&mut txn, "b1", MapPrelim::default());
    block.insert(&mut txn, "ty", "paragraph");
    block.insert(&mut txn, "children", "c_b1");
    block.insert(&mut txn, "external_id", "t_b1");
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children_map = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let children = children_map.insert(&mut txn, "c_page", ArrayPrelim::default());
    for id in child_ids {
        children.push_back(&mut txn, *id);
    }
    let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
    text_map.insert(&mut txn, "t_b1", TextPrelim::new(text));
    drop(txn);
    Parts {
        doc,
        blocks,
        children,
    }
}

fn var_uint(mut value: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    while value >= 0x80 {
        bytes.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
    bytes
}

fn nested_id(shared: &impl AsRef<yrs::branch::Branch>) -> ID {
    match shared.as_ref().id() {
        BranchID::Nested(id) => id,
        BranchID::Root(name) => panic!("{name} is a root type"),
    }
}

fn update_that_puts_text_content_into(parent: ID, content: &str) -> Vec<u8> {
    let mut bytes = vec![1, 1];
    bytes.extend(var_uint(HOSTILE_CLIENT));
    bytes.push(0);
    bytes.push(STRING_CONTENT);
    bytes.push(0);
    bytes.extend(var_uint(parent.client.get()));
    bytes.extend(var_uint(u64::from(parent.clock)));
    bytes.extend(var_uint(content.len() as u64));
    bytes.extend(content.as_bytes());
    bytes.push(0);
    bytes
}

fn state_with_text_content_in(doc: &Doc, parent: ID, content: &str) -> Vec<u8> {
    let update = update_that_puts_text_content_into(parent, content);
    doc.transact_mut()
        .apply_update(Update::decode_v1(&update).expect("the hostile update decodes"))
        .expect("the hostile update applies");
    full_state(doc)
}

fn children_list_with_text_content(content: &str) -> Vec<u8> {
    let parts = document_with_paragraph("hello", &["b1"]);
    state_with_text_content_in(&parts.doc, nested_id(&parts.children), content)
}

fn blocks_map_with_text_content(content: &str) -> Vec<u8> {
    let parts = document_with_paragraph("hello", &["b1"]);
    state_with_text_content_in(&parts.doc, nested_id(&parts.blocks), content)
}

fn list_nested_in_the_children_list_with_text_content(content: &str) -> Vec<u8> {
    let parts = document_with_paragraph("hello", &["b1"]);
    let nested = {
        let mut txn = parts.doc.transact_mut();
        let middle = parts.children.push_back(&mut txn, ArrayPrelim::default());
        middle.push_back(&mut txn, ArrayPrelim::default())
    };
    state_with_text_content_in(&parts.doc, nested_id(&nested), content)
}

fn document_beside_a_root_text(text: &str) -> Vec<u8> {
    let parts = document_with_paragraph("hello", &["b1"]);
    let notes = parts.doc.get_or_insert_text("notes");
    notes.insert(&mut parts.doc.transact_mut(), 0, text);
    full_state(&parts.doc)
}

fn within_the_limit<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    result
        .recv_timeout(LIMIT)
        .unwrap_or_else(|_| panic!("the call did not end within {LIMIT:?}"))
}

fn decoded_within_the_limit(state: Vec<u8>) -> appf_core::Result<Document> {
    within_the_limit(move || decode_document(&state))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

async fn fetch(state: &[u8]) -> appf_core::Result<Doc> {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{OBJECT}"));
            then.status(200).json_body(ok(json!({"doc_state": state})));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;
    fetch_collab_doc(&client, WS, OBJECT, 0).await
}

fn fetched_within_the_limit(state: Vec<u8>) -> appf_core::Result<Doc> {
    within_the_limit(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(fetch(&state))
    })
}

fn refused_for_text_in_a_list<T>(result: appf_core::Result<T>) {
    let message = match result {
        Ok(_) => panic!("the state was accepted"),
        Err(err) => err.to_string(),
    };
    assert!(message.contains(TEXT_IN_A_LIST), "{message}");
    assert!(
        message.contains("Open and edit it in the AppFlowy app."),
        "{message}"
    );
}

fn map_at(map: &MapRef, txn: &impl ReadTxn, key: &str) -> MapRef {
    match map.get(txn, key) {
        Some(Out::YMap(found)) => found,
        other => panic!("no map {key}: {other:?}"),
    }
}

fn fetched_children_and_text(doc: &Doc) -> (Vec<String>, String) {
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let document = map_at(&data, &txn, "document");
    let meta = map_at(&document, &txn, "meta");
    let children = match map_at(&meta, &txn, "children_map").get(&txn, "c_page") {
        Some(Out::YArray(list)) => list
            .iter(&txn)
            .map(|entry| match entry {
                Out::Any(Any::String(id)) => id.to_string(),
                other => panic!("not a plain id: {other:?}"),
            })
            .collect(),
        other => panic!("no children list: {other:?}"),
    };
    let text = match map_at(&meta, &txn, "text_map").get(&txn, "t_b1") {
        Some(Out::YText(found)) => found.get_string(&txn),
        other => panic!("no text: {other:?}"),
    };
    (children, text)
}

#[test]
fn document_whose_children_list_holds_accented_text_content_is_refused_within_10_seconds() {
    refused_for_text_in_a_list(decoded_within_the_limit(children_list_with_text_content(
        "é",
    )));
}

#[test]
fn document_whose_children_list_holds_chinese_text_content_is_refused_within_10_seconds() {
    refused_for_text_in_a_list(decoded_within_the_limit(children_list_with_text_content(
        CHINESE,
    )));
}

#[test]
fn document_whose_children_list_holds_emoji_text_content_is_refused_within_10_seconds() {
    refused_for_text_in_a_list(decoded_within_the_limit(children_list_with_text_content(
        EMOJI,
    )));
}

#[test]
fn document_whose_blocks_map_holds_accented_text_content_is_refused_within_10_seconds() {
    refused_for_text_in_a_list(decoded_within_the_limit(blocks_map_with_text_content("é")));
}

#[test]
fn fetched_collab_whose_children_list_holds_accented_text_content_is_refused_within_10_seconds() {
    refused_for_text_in_a_list(fetched_within_the_limit(children_list_with_text_content(
        "é",
    )));
}

#[test]
fn fetched_collab_whose_blocks_map_holds_accented_text_content_is_refused_within_10_seconds() {
    refused_for_text_in_a_list(fetched_within_the_limit(blocks_map_with_text_content("é")));
}

#[test]
fn document_whose_children_list_holds_megabytes_of_accented_text_content_is_refused_within_10_seconds(
) {
    refused_for_text_in_a_list(decoded_within_the_limit(children_list_with_text_content(
        &"é".repeat(4 * 1024 * 1024),
    )));
}

#[test]
fn document_whose_list_nested_in_the_children_list_holds_accented_text_content_is_refused_within_10_seconds(
) {
    refused_for_text_in_a_list(decoded_within_the_limit(
        list_nested_in_the_children_list_with_text_content("é"),
    ));
}

#[test]
fn document_whose_children_list_holds_ascii_text_content_reads_one_entry_per_character_as_before() {
    let document =
        decoded_within_the_limit(children_list_with_text_content("abc")).expect("decoded");
    assert_eq!(document.children_map["c_page"], ["b1", "a", "b", "c"]);
}

#[test]
fn document_beside_a_root_text_with_accents_chinese_and_emoji_reads_as_before() {
    let text = format!("{ACCENTS} {CHINESE} {EMOJI}");
    let state = document_beside_a_root_text(&text);
    let document = decoded_within_the_limit(state.clone()).expect("decoded");
    assert_eq!(document.children_map["c_page"], ["b1"]);
    let doc = fetched_within_the_limit(state).expect("fetched");
    let notes = doc.get_or_insert_text("notes");
    assert_eq!(notes.get_string(&doc.transact()), text);
}

#[test]
fn normal_document_with_accents_chinese_and_emoji_in_its_text_and_its_child_ids_reads_as_before() {
    let text = format!("{ACCENTS} {CHINESE} {EMOJI}");
    let ids = ["b1", "bloc-é", "块", "b😀"];
    let state = full_state(&document_with_paragraph(&text, &ids).doc);
    let document = decoded_within_the_limit(state.clone()).expect("decoded");
    assert_eq!(document.page_id, "page");
    assert_eq!(document.children_map["c_page"], ids);
    assert_eq!(
        document.text_map["t_b1"],
        vec![DeltaOp::plain(text.as_str())]
    );
    let doc = fetched_within_the_limit(state).expect("fetched");
    let (children, fetched_text) = fetched_children_and_text(&doc);
    assert_eq!(children, ids);
    assert_eq!(fetched_text, text);
}
