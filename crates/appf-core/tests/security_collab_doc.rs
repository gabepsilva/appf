use appf_core::collab_doc::{
    delete_block_from_parent, rebuild_document_from_blocks, update_block_text,
};
use appf_core::collab_edit::fetch_collab_doc;
use appf_core::markdown::Block;
use appf_core::AppFlowyClient;
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, GetString, In, Map, MapPrelim, MapRef, Out, ReadTxn,
    StateVector, Text, Transact, TransactionMut,
};

const WS: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const OBJECT: &str = "11111111-2222-4333-8444-555555555555";
const DEPTH: usize = 50_000;
const NOT_LINKED: &str = "is not linked in any children list";

struct Parts {
    blocks: MapRef,
    children_map: MapRef,
    text_map: MapRef,
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

fn skeleton(doc: &Doc) -> Parts {
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = data.insert(&mut txn, "document", MapPrelim::default());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
    let page = blocks.insert(&mut txn, "page", MapPrelim::default());
    page.insert(&mut txn, "ty", "page");
    page.insert(&mut txn, "children", "c_page");
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children_map = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
    Parts {
        blocks,
        children_map,
        text_map,
    }
}

fn add_paragraph(parts: &Parts, txn: &mut TransactionMut, id: &str, text: &str) {
    let block = parts.blocks.insert(txn, id, MapPrelim::default());
    block.insert(txn, "ty", "paragraph");
    block.insert(txn, "children", format!("c_{id}"));
    block.insert(txn, "external_id", format!("t_{id}"));
    parts
        .text_map
        .insert(txn, format!("t_{id}"), TextPrelim::new(text));
}

fn add_children(parts: &Parts, txn: &mut TransactionMut, key: &str, ids: &[&str]) -> ArrayRef {
    let list = parts.children_map.insert(txn, key, ArrayPrelim::default());
    for id in ids {
        list.push_back(txn, *id);
    }
    list
}

fn nest_arrays(txn: &mut TransactionMut, top: ArrayRef) {
    let mut array = top;
    for _ in 0..DEPTH {
        array = array.push_back(txn, ArrayPrelim::default());
    }
}

fn nest_maps(txn: &mut TransactionMut, top: MapRef) {
    let mut map = top;
    for _ in 0..DEPTH {
        map = map.insert(txn, "k", MapPrelim::default());
    }
}

fn push_deep_array(txn: &mut TransactionMut, list: &ArrayRef) {
    let top = list.push_back(txn, ArrayPrelim::default());
    nest_arrays(txn, top);
}

fn push_deep_map(txn: &mut TransactionMut, list: &ArrayRef) {
    let top = list.push_back(txn, MapPrelim::default());
    nest_maps(txn, top);
}

fn map_at(map: &MapRef, txn: &impl ReadTxn, key: &str) -> MapRef {
    match map.get(txn, key) {
        Some(Out::YMap(found)) => found,
        other => panic!("no map {key}: {other:?}"),
    }
}

fn meta_map(doc: &Doc, name: &str) -> MapRef {
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let document = map_at(&data, &txn, "document");
    let meta = map_at(&document, &txn, "meta");
    map_at(&meta, &txn, name)
}

fn entry_kind(out: Out) -> String {
    match out {
        Out::Any(Any::String(id)) => id.to_string(),
        Out::Any(any) => format!("any {any}"),
        Out::YArray(_) => "<array>".into(),
        Out::YMap(_) => "<map>".into(),
        Out::YText(_) => "<text>".into(),
        _ => "<other>".into(),
    }
}

fn children(doc: &Doc, key: &str) -> Vec<String> {
    let children_map = meta_map(doc, "children_map");
    let txn = doc.transact();
    match children_map.get(&txn, key) {
        Some(Out::YArray(list)) => list.iter(&txn).map(entry_kind).collect(),
        other => panic!("no children list {key}: {other:?}"),
    }
}

fn text(doc: &Doc, key: &str) -> String {
    let text_map = meta_map(doc, "text_map");
    let txn = doc.transact();
    match text_map.get(&txn, key) {
        Some(Out::YText(found)) => found.get_string(&txn),
        other => panic!("no text {key}: {other:?}"),
    }
}

fn paragraph(text: &str) -> Block {
    Block::new("paragraph", json!({"delta": [{"insert": text}]}))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

async fn client_for(server: &MockServer) -> AppFlowyClient {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;
    client
}

fn hostile_children_doc() -> Doc {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    add_paragraph(&parts, &mut txn, "b1", "one");
    add_paragraph(&parts, &mut txn, "b2", "two");
    let page = add_children(&parts, &mut txn, "c_page", &[]);
    push_deep_array(&mut txn, &page);
    page.push_back(&mut txn, "b1");
    push_deep_map(&mut txn, &page);
    page.push_back(&mut txn, "b2");
    let nested = add_children(&parts, &mut txn, "c_b1", &[]);
    push_deep_array(&mut txn, &nested);
    let other = add_children(&parts, &mut txn, "c_b2", &[]);
    push_deep_map(&mut txn, &other);
    drop(txn);
    doc
}

fn normal_doc() -> Doc {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    for (id, text) in [("b1", "one"), ("b2", "two"), ("b3", "three"), ("n1", "in")] {
        add_paragraph(&parts, &mut txn, id, text);
    }
    add_children(&parts, &mut txn, "c_page", &["b1", "b2", "b3"]);
    add_children(&parts, &mut txn, "c_b1", &["n1"]);
    add_children(&parts, &mut txn, "c_b2", &[]);
    drop(txn);
    doc
}

#[tokio::test]
async fn block_is_detached_from_a_server_document_whose_children_lists_hold_shared_types_nested_50_000_deep(
) {
    let server = MockServer::start_async().await;
    let state = full_state(&hostile_children_doc());
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{OBJECT}"));
            then.status(200).json_body(ok(json!({"doc_state": state})));
        })
        .await;
    let client = client_for(&server).await;
    let doc = fetch_collab_doc(&client, WS, OBJECT, 0)
        .await
        .expect("fetched");
    let outcome = delete_block_from_parent(&doc, "b2").expect("detached");
    assert_eq!(outcome.children_id, "c_page");
    assert_eq!(outcome.index, 3);
    assert_eq!(children(&doc, "c_page"), ["<array>", "b1", "<map>"]);
    assert_eq!(children(&doc, "c_b1"), ["<array>"]);
    assert_eq!(children(&doc, "c_b2"), ["<map>"]);
}

#[test]
fn block_behind_only_deeply_nested_shared_types_is_reported_as_not_linked() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    add_paragraph(&parts, &mut txn, "b1", "one");
    let page = add_children(&parts, &mut txn, "c_page", &[]);
    push_deep_array(&mut txn, &page);
    push_deep_map(&mut txn, &page);
    drop(txn);
    let err = delete_block_from_parent(&doc, "b1").expect_err("not linked");
    assert!(err.to_string().contains(NOT_LINKED), "{err}");
    assert_eq!(children(&doc, "c_page"), ["<array>", "<map>"]);
}

#[test]
fn empty_block_id_never_matches_a_shared_type_in_a_children_list() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    add_paragraph(&parts, &mut txn, "", "nameless");
    let page = add_children(&parts, &mut txn, "c_page", &[]);
    push_deep_array(&mut txn, &page);
    page.push_back(&mut txn, ArrayPrelim::default());
    page.push_back(&mut txn, MapPrelim::default());
    page.push_back(&mut txn, TextPrelim::new(""));
    drop(txn);
    let err = delete_block_from_parent(&doc, "").expect_err("not linked");
    assert!(err.to_string().contains(NOT_LINKED), "{err}");
    assert_eq!(
        children(&doc, "c_page"),
        ["<array>", "<array>", "<map>", "<text>"]
    );
}

#[test]
fn normal_document_gives_the_same_children_list_and_index_as_before() {
    let doc = normal_doc();
    let outcome = delete_block_from_parent(&doc, "b2").expect("detached");
    assert_eq!((outcome.children_id.as_str(), outcome.index), ("c_page", 1));
    assert_eq!(children(&doc, "c_page"), ["b1", "b3"]);

    let outcome = delete_block_from_parent(&doc, "n1").expect("detached");
    assert_eq!((outcome.children_id.as_str(), outcome.index), ("c_b1", 0));
    assert!(children(&doc, "c_b1").is_empty());

    let outcome = delete_block_from_parent(&doc, "b3").expect("detached");
    assert_eq!((outcome.children_id.as_str(), outcome.index), ("c_page", 1));
    assert_eq!(children(&doc, "c_page"), ["b1"]);

    let err = delete_block_from_parent(&doc, "b2").expect_err("already detached");
    assert!(err.to_string().contains(NOT_LINKED), "{err}");
    let err = delete_block_from_parent(&doc, "missing").expect_err("no such block");
    assert!(err.to_string().contains("is not in this document"), "{err}");
    assert_eq!(text(&doc, "t_b2"), "two");
}

#[test]
fn block_id_stored_as_a_number_or_a_boolean_still_matches_its_text_form() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    add_paragraph(&parts, &mut txn, "7", "seven");
    add_paragraph(&parts, &mut txn, "true", "yes");
    let page = add_children(&parts, &mut txn, "c_page", &["b0"]);
    page.push_back(&mut txn, In::from(Any::from(7i64)));
    page.push_back(&mut txn, In::from(Any::from(true)));
    drop(txn);
    let outcome = delete_block_from_parent(&doc, "true").expect("detached");
    assert_eq!((outcome.children_id.as_str(), outcome.index), ("c_page", 2));
    let outcome = delete_block_from_parent(&doc, "7").expect("detached");
    assert_eq!((outcome.children_id.as_str(), outcome.index), ("c_page", 1));
    assert_eq!(children(&doc, "c_page"), ["b0"]);
}

fn state_vector(doc: &Doc) -> StateVector {
    doc.transact().state_vector()
}

fn block_value(doc: &Doc, id: &str, key: &str) -> String {
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let document = map_at(&data, &txn, "document");
    let blocks = map_at(&document, &txn, "blocks");
    let block = map_at(&blocks, &txn, id);
    block.get(&txn, key).map(entry_kind).unwrap_or_default()
}

fn embed_deep_array(parts: &Parts, txn: &mut TransactionMut, key: &str, index: u32) {
    let Some(Out::YText(found)) = parts.text_map.get(txn, key) else {
        panic!("no text {key}");
    };
    let top = found.insert_embed(txn, index, ArrayPrelim::default());
    nest_arrays(txn, top);
}

#[test]
fn rebuild_refuses_root_children_that_hold_a_shared_type_nested_50_000_deep_and_writes_nothing() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    add_paragraph(&parts, &mut txn, "b1", "one");
    let page = add_children(&parts, &mut txn, "c_page", &["b1"]);
    push_deep_array(&mut txn, &page);
    push_deep_map(&mut txn, &page);
    drop(txn);
    let before = state_vector(&doc);
    let err = rebuild_document_from_blocks(&doc, &[paragraph("fresh")]).expect_err("refused");
    let message = err.to_string();
    assert!(message.contains("c_page holds a shared type"), "{message}");
    assert!(message.contains("no changes were written"), "{message}");
    assert_eq!(state_vector(&doc), before);
    assert_eq!(children(&doc, "c_page"), ["b1", "<array>", "<map>"]);
}

#[test]
fn rebuild_refuses_root_children_that_hold_an_empty_shared_type() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    let page = add_children(&parts, &mut txn, "c_page", &["b1"]);
    page.push_back(&mut txn, TextPrelim::new("b2"));
    drop(txn);
    let err = rebuild_document_from_blocks(&doc, &[paragraph("fresh")]).expect_err("refused");
    assert!(err.to_string().contains("holds a shared type"), "{err}");
    assert_eq!(children(&doc, "c_page"), ["b1", "<text>"]);
}

#[test]
fn text_update_refuses_a_text_with_an_embedded_shared_type_nested_50_000_deep_and_writes_nothing() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    add_paragraph(&parts, &mut txn, "b1", "one");
    add_children(&parts, &mut txn, "c_page", &["b1"]);
    embed_deep_array(&parts, &mut txn, "t_b1", 1);
    drop(txn);
    let before = state_vector(&doc);
    let err = update_block_text(&doc, "b1", "fresh").expect_err("refused");
    let message = err.to_string();
    assert!(
        message.contains("shared type embedded in its text"),
        "{message}"
    );
    assert!(message.contains("no changes were written"), "{message}");
    assert_eq!(state_vector(&doc), before);
    assert_eq!(text(&doc, "t_b1"), "one");
}

#[test]
fn text_update_leaves_a_last_modified_nested_50_000_deep_in_place_and_writes_the_text() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    add_paragraph(&parts, &mut txn, "b1", "one");
    add_children(&parts, &mut txn, "c_page", &["b1"]);
    let block = map_at(&parts.blocks, &txn, "b1");
    let top = block.insert(&mut txn, "last_modified", MapPrelim::default());
    nest_maps(&mut txn, top);
    drop(txn);
    assert_eq!(
        update_block_text(&doc, "b1", "fresh").expect("written"),
        "t_b1"
    );
    assert_eq!(text(&doc, "t_b1"), "fresh");
    assert_eq!(block_value(&doc, "b1", "last_modified"), "<map>");
}

#[test]
fn normal_document_text_update_stamps_last_modified_in_its_own_kind_as_before() {
    let doc = normal_doc();
    {
        let data = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let document = map_at(&data, &txn, "document");
        let blocks = map_at(&document, &txn, "blocks");
        map_at(&blocks, &txn, "b1").insert(&mut txn, "last_modified", "1");
        map_at(&blocks, &txn, "b2").insert(&mut txn, "last_modified", In::from(Any::from(1i64)));
    }
    assert_eq!(
        update_block_text(&doc, "b1", "**bold** and *ital*").expect("written"),
        "t_b1"
    );
    assert_eq!(update_block_text(&doc, "b2", "").expect("written"), "t_b2");
    assert_eq!(
        update_block_text(&doc, "b3", "plain é 😀").expect("written"),
        "t_b3"
    );
    assert_eq!(text(&doc, "t_b1"), "bold and ital");
    assert_eq!(text(&doc, "t_b2"), "");
    assert_eq!(text(&doc, "t_b3"), "plain é 😀");

    let text_stamp = block_value(&doc, "b1", "last_modified");
    assert!(
        text_stamp.parse::<i64>().expect("a string of digits") > 1,
        "{text_stamp}"
    );
    let number_stamp = block_value(&doc, "b2", "last_modified");
    let number = number_stamp.strip_prefix("any ").expect("a number");
    assert!(number.parse::<i64>().expect("digits") > 1, "{number_stamp}");
    assert_eq!(block_value(&doc, "b3", "last_modified"), "");
}

#[test]
fn normal_document_rebuild_detaches_the_old_blocks_and_links_the_new_ones_as_before() {
    let doc = normal_doc();
    let outcome = rebuild_document_from_blocks(&doc, &[paragraph("alpha"), paragraph("beta")])
        .expect("rebuilt");
    assert_eq!(outcome.removed_existing, 3);
    assert_eq!(outcome.rebuilt_blocks, 2);
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    let linked = children(&doc, "c_page");
    assert_eq!(linked.len(), 2);
    let texts: Vec<String> = linked
        .iter()
        .map(|id| {
            assert!(!["b1", "b2", "b3"].contains(&id.as_str()), "{id}");
            text(&doc, &block_value(&doc, id, "external_id"))
        })
        .collect();
    assert_eq!(texts, ["alpha", "beta"]);
    assert_eq!(text(&doc, "t_b1"), "one");
    assert_eq!(children(&doc, "c_b1"), ["n1"]);
}
