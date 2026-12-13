use std::sync::mpsc;
use std::time::Duration;

use appf_core::collab::{decode_document, refuse_nested_value, Document};
use appf_core::collab_edit::fetch_collab_doc;
use appf_core::{AppFlowyClient, Error};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::updates::decoder::Decode;
use yrs::{
    Array, ArrayPrelim, ArrayRef, BranchID, Doc, GetString, Map, MapPrelim, Out, ReadTxn,
    StateVector, Text, Transact, Update, ID,
};

const WS: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const OBJECT: &str = "11111111-2222-4333-8444-555555555555";
const SOURCE_CLIENT: u64 = 1;
const HOSTILE_CLIENT: u64 = 2;
const DELETED_CONTENT: u8 = 1;
const JSON_CONTENT: u8 = 2;
const BINARY_CONTENT: u8 = 3;
const STRING_CONTENT: u8 = 4;
const EMBED_CONTENT: u8 = 5;
const FORMAT_CONTENT: u8 = 6;
const TYPE_CONTENT: u8 = 7;
const WEAK_LINK_TYPE: u8 = 7;
const UNDEFINED_TYPE: u8 = 15;
const LIMIT: Duration = Duration::from_secs(10);
const TEXT_IN_A_LIST: &str = "holds text content where list values belong";
const MIXED: &str = "café 你好 😀";

enum Parent<'a> {
    Root(&'a str),
    Nested(ID),
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

fn document_with_paragraph() -> (Doc, ArrayRef) {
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
    children.push_back(&mut txn, "b1");
    let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
    text_map.insert(&mut txn, "t_b1", TextPrelim::new("hello"));
    drop(txn);
    (doc, children)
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

fn var_string(text: &str) -> Vec<u8> {
    let mut bytes = var_uint(text.len() as u64);
    bytes.extend(text.as_bytes());
    bytes
}

fn nested_id(shared: &impl AsRef<yrs::branch::Branch>) -> ID {
    match shared.as_ref().id() {
        BranchID::Nested(id) => id,
        BranchID::Root(name) => panic!("{name} is a root type"),
    }
}

fn update_with_items(items: &[(Parent, u8, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = vec![1];
    bytes.extend(var_uint(items.len() as u64));
    bytes.extend(var_uint(HOSTILE_CLIENT));
    bytes.push(0);
    for (parent, content_kind, content) in items {
        bytes.push(*content_kind);
        match parent {
            Parent::Root(name) => {
                bytes.push(1);
                bytes.extend(var_string(name));
            }
            Parent::Nested(id) => {
                bytes.push(0);
                bytes.extend(var_uint(id.client.get()));
                bytes.extend(var_uint(u64::from(id.clock)));
            }
        }
        bytes.extend(content);
    }
    bytes.push(0);
    bytes
}

fn state_after(doc: &Doc, update: &[u8]) -> Vec<u8> {
    doc.transact_mut()
        .apply_update(Update::decode_v1(update).expect("the hostile update decodes"))
        .expect("the hostile update applies");
    full_state(doc)
}

fn data_root_with_text_content_in_its_list(content: &str) -> Vec<u8> {
    let (doc, _) = document_with_paragraph();
    let update = update_with_items(&[(Parent::Root("data"), STRING_CONTENT, var_string(content))]);
    state_after(&doc, &update)
}

fn children_list_with(content_kind: u8, content: Vec<u8>) -> Vec<u8> {
    let (doc, children) = document_with_paragraph();
    let update =
        update_with_items(&[(Parent::Nested(nested_id(&children)), content_kind, content)]);
    state_after(&doc, &update)
}

fn children_list_with_a_type_that_holds_text_content(type_ref: u8, content: &str) -> Vec<u8> {
    let (doc, children) = document_with_paragraph();
    let update = update_with_items(&[
        (
            Parent::Nested(nested_id(&children)),
            TYPE_CONTENT,
            vec![type_ref],
        ),
        (
            Parent::Nested(ID::new(yrs::block::ClientID::new(HOSTILE_CLIENT), 0)),
            STRING_CONTENT,
            var_string(content),
        ),
    ]);
    state_after(&doc, &update)
}

fn data_root_with_a_weak_link() -> Vec<u8> {
    let mut link = vec![WEAK_LINK_TYPE, 0];
    link.extend(var_uint(SOURCE_CLIENT));
    link.extend(var_uint(0));
    update_with_items(&[(Parent::Root("data"), TYPE_CONTENT, link)])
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
    match result {
        Ok(_) => panic!("the state was accepted"),
        Err(err) => {
            let message = err.to_string();
            assert!(message.contains(TEXT_IN_A_LIST), "{message}");
            assert!(matches!(err, Error::Validation(_)), "{err:?}");
        }
    }
}

#[test]
fn document_whose_data_root_holds_accented_text_content_in_its_list_is_refused_within_10_seconds() {
    refused_for_text_in_a_list(decoded_within_the_limit(
        data_root_with_text_content_in_its_list("é"),
    ));
}

#[test]
fn fetched_collab_whose_data_root_holds_mixed_text_content_in_its_list_is_refused_within_10_seconds(
) {
    refused_for_text_in_a_list(fetched_within_the_limit(
        data_root_with_text_content_in_its_list(MIXED),
    ));
}

#[test]
fn document_whose_data_root_holds_ascii_text_content_in_its_list_reads_as_before() {
    let document =
        decoded_within_the_limit(data_root_with_text_content_in_its_list("abc")).expect("decoded");
    assert_eq!(document.children_map["c_page"], ["b1"]);
}

#[test]
fn nested_value_check_on_a_root_map_with_accented_text_content_in_its_list_refuses_within_10_seconds(
) {
    let state = data_root_with_text_content_in_its_list("é");
    let message = within_the_limit(move || {
        let doc = Doc::new();
        doc.transact_mut()
            .apply_update(Update::decode_v1(&state).expect("the state decodes"))
            .expect("the state applies");
        let data = doc.get_or_insert_map("data");
        let txn = doc.transact();
        refuse_nested_value(&Out::YMap(data), &txn, "The root")
            .expect_err("refused")
            .to_string()
    });
    assert!(
        message.contains("The root holds a nested value"),
        "{message}"
    );
}

#[test]
fn root_text_beside_the_document_keeps_its_accents_chinese_and_emoji() {
    let (doc, _) = document_with_paragraph();
    let notes = doc.get_or_insert_text("notes");
    notes.insert(&mut doc.transact_mut(), 0, MIXED);
    let fetched = fetched_within_the_limit(full_state(&doc)).expect("fetched");
    let notes = fetched.get_or_insert_text("notes");
    assert_eq!(notes.get_string(&fetched.transact()), MIXED);
}

#[test]
fn document_whose_data_root_holds_a_weak_link_is_refused_within_10_seconds() {
    let message = decoded_within_the_limit(data_root_with_a_weak_link())
        .expect_err("refused")
        .to_string();
    assert!(message.contains("invalid yjs update"), "{message}");
}

#[test]
fn fetched_collab_whose_data_root_holds_a_weak_link_is_refused_within_10_seconds() {
    let message = match fetched_within_the_limit(data_root_with_a_weak_link()) {
        Ok(_) => panic!("the state was accepted"),
        Err(err) => err.to_string(),
    };
    assert!(message.contains("invalid yjs update"), "{message}");
}

#[test]
fn document_whose_children_list_holds_an_untyped_value_with_accented_text_reads_within_10_seconds()
{
    let state = children_list_with_a_type_that_holds_text_content(UNDEFINED_TYPE, "é");
    let document = decoded_within_the_limit(state).expect("decoded");
    assert_eq!(
        document.children_map["c_page"].first().map(String::as_str),
        Some("b1")
    );
}

#[test]
fn document_whose_children_list_holds_an_xml_fragment_with_accented_text_is_refused_within_10_seconds(
) {
    refused_for_text_in_a_list(decoded_within_the_limit(
        children_list_with_a_type_that_holds_text_content(4, "é"),
    ));
}

#[test]
fn document_whose_children_list_holds_format_content_ends_within_10_seconds() {
    let mut content = var_string("bold");
    content.extend(var_string("\"é\""));
    let _ = decoded_within_the_limit(children_list_with(FORMAT_CONTENT, content));
}

#[test]
fn document_whose_children_list_holds_embed_content_ends_within_10_seconds() {
    let _ = decoded_within_the_limit(children_list_with(EMBED_CONTENT, var_string("\"é\"")));
}

#[test]
fn document_whose_children_list_holds_deleted_content_ends_within_10_seconds() {
    let _ = decoded_within_the_limit(children_list_with(DELETED_CONTENT, var_uint(3)));
}

#[test]
fn document_whose_children_list_holds_json_content_with_accents_ends_within_10_seconds() {
    let mut content = var_uint(1);
    content.extend(var_string("\"é\""));
    content.extend(var_string("\"你好\""));
    let _ = decoded_within_the_limit(children_list_with(JSON_CONTENT, content));
}

#[test]
fn update_whose_json_content_declares_two_billion_entries_is_refused_within_10_seconds() {
    let mut content = var_uint(2_000_000_000);
    content.extend(var_string("\"é\""));
    let state = update_with_items(&[(Parent::Root("data"), JSON_CONTENT, content)]);
    let message = decoded_within_the_limit(state)
        .expect_err("refused")
        .to_string();
    assert!(message.contains("invalid yjs update"), "{message}");
}

#[test]
fn document_whose_children_list_holds_binary_content_ends_within_10_seconds() {
    let mut content = var_uint(3);
    content.extend([0xc3, 0xa9, 0xff]);
    let _ = decoded_within_the_limit(children_list_with(BINARY_CONTENT, content));
}
