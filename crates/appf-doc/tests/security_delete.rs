use appf_core::delta::DeltaOp;
use appf_core::{AppFlowyClient, Ctx};
use appf_doc::edit::remove_blocks;
use appf_doc::ops::mark_row_body_filled;
use appf_doc::slash::{insert_tree, BlockSpec};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::branch::BranchPtr;
use yrs::types::text::TextPrelim;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, GetString, In, Map, MapPrelim, MapRef, Out, ReadTxn,
    StateVector, Text, Transact, TransactionMut,
};

const WS: &str = "11111111-1111-1111-1111-111111111111";
const ROW: &str = "a0000009-0000-4000-8000-000000000009";
const DEPTH: usize = 50_000;
const NESTED: &str = "holds a nested value where a plain one belongs";
const UNCHANGED: &str = "no changes were written";

struct Parts {
    blocks: MapRef,
    meta: MapRef,
    children_map: MapRef,
    text_map: MapRef,
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

fn state_vector(doc: &Doc) -> StateVector {
    doc.transact().state_vector()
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
        meta,
        children_map,
        text_map,
    }
}

fn add_paragraph(parts: &Parts, txn: &mut TransactionMut, id: &str, text: &str) -> MapRef {
    let block = parts.blocks.insert(txn, id, MapPrelim::default());
    block.insert(txn, "ty", "paragraph");
    block.insert(txn, "children", format!("c_{id}"));
    block.insert(txn, "external_id", format!("t_{id}"));
    parts
        .text_map
        .insert(txn, format!("t_{id}"), TextPrelim::new(text));
    block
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

fn put_deep_map(txn: &mut TransactionMut, map: &MapRef, key: &str) {
    let top = map.insert(txn, key, MapPrelim::default());
    nest_maps(txn, top);
}

fn put_deep_array(txn: &mut TransactionMut, map: &MapRef, key: &str) {
    let top = map.insert(txn, key, ArrayPrelim::default());
    nest_arrays(txn, top);
}

fn map_at(map: &MapRef, txn: &impl ReadTxn, key: &str) -> MapRef {
    match map.get(txn, key) {
        Some(Out::YMap(found)) => found,
        other => panic!("no map {key}: {other:?}"),
    }
}

fn document_part(doc: &Doc, path: &[&str]) -> MapRef {
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let mut map = map_at(&data, &txn, "document");
    for key in path {
        map = map_at(&map, &txn, key);
    }
    map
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

fn kind_at(doc: &Doc, path: &[&str], key: &str) -> String {
    let map = document_part(doc, path);
    let txn = doc.transact();
    map.get(&txn, key).map(entry_kind).unwrap_or_default()
}

fn children(doc: &Doc, key: &str) -> Vec<String> {
    let children_map = document_part(doc, &["meta", "children_map"]);
    let txn = doc.transact();
    match children_map.get(&txn, key) {
        Some(Out::YArray(list)) => list.iter(&txn).map(entry_kind).collect(),
        other => panic!("no children list {key}: {other:?}"),
    }
}

fn text(doc: &Doc, key: &str) -> String {
    let text_map = document_part(doc, &["meta", "text_map"]);
    let txn = doc.transact();
    match text_map.get(&txn, key) {
        Some(Out::YText(found)) => found.get_string(&txn),
        other => panic!("no text {key}: {other:?}"),
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(ToString::to_string).collect()
}

fn refused_without_a_write(doc: &Doc, before: &StateVector, err: &appf_core::Error) {
    let message = err.to_string();
    assert!(
        matches!(err, appf_core::Error::Validation(_)),
        "{message}"
    );
    assert!(message.contains(NESTED), "{message}");
    assert!(message.contains(UNCHANGED), "{message}");
    assert_eq!(&state_vector(doc), before);
}

fn one_block_doc(spoil: impl FnOnce(&Parts, &mut TransactionMut, &MapRef)) -> Doc {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    let block = add_paragraph(&parts, &mut txn, "b1", "one");
    add_paragraph(&parts, &mut txn, "b2", "two");
    add_children(&parts, &mut txn, "c_page", &["b1", "b2"]);
    add_children(&parts, &mut txn, "c_b2", &[]);
    spoil(&parts, &mut txn, &block);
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
    add_children(&parts, &mut txn, "c_b3", &[]);
    add_children(&parts, &mut txn, "c_n1", &[]);
    drop(txn);
    doc
}

#[test]
fn remove_refuses_a_block_whose_entry_holds_a_map_nested_50_000_deep_and_writes_nothing() {
    let doc = one_block_doc(|_, txn, block| {
        put_deep_map(txn, block, "last_modified");
    });
    let before = state_vector(&doc);
    let err = remove_blocks(&doc, &ids(&["b1"])).expect_err("refused");
    refused_without_a_write(&doc, &before, &err);
    assert_eq!(children(&doc, "c_page"), ["b1", "b2"]);
    assert_eq!(kind_at(&doc, &["blocks", "b1"], "last_modified"), "<map>");
}

#[test]
fn remove_refuses_a_block_whose_children_list_holds_an_array_nested_50_000_deep_and_writes_nothing(
) {
    let doc = one_block_doc(|parts, txn, _| {
        let list = add_children(parts, txn, "c_b1", &[]);
        push_deep_array(txn, &list);
    });
    let before = state_vector(&doc);
    let err = remove_blocks(&doc, &ids(&["b1"])).expect_err("refused");
    refused_without_a_write(&doc, &before, &err);
    assert_eq!(children(&doc, "c_page"), ["b1", "b2"]);
    assert_eq!(children(&doc, "c_b1"), ["<array>"]);
}

#[test]
fn remove_refuses_a_block_whose_text_embeds_an_array_nested_50_000_deep_and_writes_nothing() {
    let doc = one_block_doc(|parts, txn, _| {
        let Some(Out::YText(found)) = parts.text_map.get(txn, "t_b1") else {
            panic!("no text");
        };
        let top = found.insert_embed(txn, 1, ArrayPrelim::default());
        nest_arrays(txn, top);
    });
    let before = state_vector(&doc);
    let err = remove_blocks(&doc, &ids(&["b1"])).expect_err("refused");
    refused_without_a_write(&doc, &before, &err);
    assert_eq!(children(&doc, "c_page"), ["b1", "b2"]);
    assert_eq!(text(&doc, "t_b1"), "one");
}

#[test]
fn remove_refuses_a_children_entry_that_is_a_map_nested_50_000_deep_and_writes_nothing() {
    let doc = one_block_doc(|parts, txn, _| {
        put_deep_map(txn, &parts.children_map, "c_b1");
    });
    let before = state_vector(&doc);
    let err = remove_blocks(&doc, &ids(&["b1"])).expect_err("refused");
    refused_without_a_write(&doc, &before, &err);
    assert_eq!(kind_at(&doc, &["meta", "children_map"], "c_b1"), "<map>");
}

#[test]
fn remove_refuses_a_text_entry_that_is_an_array_nested_50_000_deep_and_writes_nothing() {
    let doc = one_block_doc(|parts, txn, _| {
        put_deep_array(txn, &parts.text_map, "t_b1");
    });
    let before = state_vector(&doc);
    let err = remove_blocks(&doc, &ids(&["b1"])).expect_err("refused");
    refused_without_a_write(&doc, &before, &err);
    assert_eq!(kind_at(&doc, &["meta", "text_map"], "t_b1"), "<array>");
}

#[test]
fn remove_refuses_a_nested_block_whose_entry_holds_a_map_nested_50_000_deep_and_writes_nothing() {
    let doc = normal_doc();
    {
        let blocks = document_part(&doc, &["blocks"]);
        let mut txn = doc.transact_mut();
        let nested = map_at(&blocks, &txn, "n1");
        put_deep_map(&mut txn, &nested, "data");
    }
    let before = state_vector(&doc);
    let err = remove_blocks(&doc, &ids(&["b1"])).expect_err("refused");
    refused_without_a_write(&doc, &before, &err);
    assert_eq!(children(&doc, "c_page"), ["b1", "b2", "b3"]);
    assert_eq!(children(&doc, "c_b1"), ["n1"]);
}

#[test]
fn remove_refuses_a_block_map_that_also_holds_list_items_nested_50_000_deep_and_writes_nothing() {
    let doc = one_block_doc(|_, txn, block| {
        let as_list = ArrayRef::from(BranchPtr::from(block.as_ref()));
        push_deep_array(txn, &as_list);
    });
    let before = state_vector(&doc);
    let err = remove_blocks(&doc, &ids(&["b1"])).expect_err("refused");
    refused_without_a_write(&doc, &before, &err);
    assert_eq!(children(&doc, "c_page"), ["b1", "b2"]);
}

#[test]
fn remove_refuses_a_children_list_that_also_holds_keyed_values_nested_50_000_deep_and_writes_nothing(
) {
    let doc = one_block_doc(|parts, txn, _| {
        let list = add_children(parts, txn, "c_b1", &[]);
        let as_map = MapRef::from(BranchPtr::from(list.as_ref()));
        put_deep_map(txn, &as_map, "hidden");
    });
    let before = state_vector(&doc);
    let err = remove_blocks(&doc, &ids(&["b1"])).expect_err("refused");
    refused_without_a_write(&doc, &before, &err);
    assert_eq!(children(&doc, "c_page"), ["b1", "b2"]);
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
    add_children(&parts, &mut txn, "c_", &[]);
    drop(txn);
    assert_eq!(remove_blocks(&doc, &ids(&[""])).expect("removed"), [""]);
    assert_eq!(
        children(&doc, "c_page"),
        ["<array>", "<array>", "<map>", "<text>"]
    );
    assert_eq!(kind_at(&doc, &["blocks"], ""), "");
    assert_eq!(kind_at(&doc, &["meta", "children_map"], "c_"), "");
    assert_eq!(kind_at(&doc, &["meta", "text_map"], "t_"), "");
}

#[test]
fn remove_leaves_shared_types_nested_50_000_deep_in_other_children_lists_in_place() {
    let doc = one_block_doc(|parts, txn, _| {
        add_children(parts, txn, "c_b1", &[]);
        let Some(Out::YArray(page)) = parts.children_map.get(txn, "c_page") else {
            panic!("no page list");
        };
        push_deep_array(txn, &page);
        let Some(Out::YArray(other)) = parts.children_map.get(txn, "c_b2") else {
            panic!("no other list");
        };
        push_deep_array(txn, &other);
    });
    assert_eq!(remove_blocks(&doc, &ids(&["b1"])).expect("removed"), ["b1"]);
    assert_eq!(children(&doc, "c_page"), ["b2", "<array>"]);
    assert_eq!(children(&doc, "c_b2"), ["<array>"]);
}

#[test]
fn remove_works_after_the_server_state_already_deleted_a_map_nested_50_000_deep_in_the_block() {
    let source = Doc::with_options(yrs::Options {
        skip_gc: true,
        ..yrs::Options::default()
    });
    let parts = skeleton(&source);
    {
        let mut txn = source.transact_mut();
        let block = add_paragraph(&parts, &mut txn, "b1", "one");
        add_children(&parts, &mut txn, "c_page", &["b1"]);
        add_children(&parts, &mut txn, "c_b1", &[]);
        put_deep_map(&mut txn, &block, "old");
    }
    let state = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(1024 * 1024 * 1024)
            .spawn_scoped(scope, || {
                let block = map_at(&parts.blocks, &source.transact(), "b1");
                block.remove(&mut source.transact_mut(), "old");
                full_state(&source)
            })
            .expect("thread")
            .join()
            .expect("deleted in the source")
    });
    let document = appf_core::collab::decode_document(&state).expect("decoded");
    assert!(document.blocks.contains_key("b1"));
    let doc = fetched(&state);
    assert_eq!(remove_blocks(&doc, &ids(&["b1"])).expect("removed"), ["b1"]);
    assert!(children(&doc, "c_page").is_empty());
}

fn fetched(state: &[u8]) -> Doc {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    runtime.block_on(async {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET)
                    .path(format!("/api/workspace/v1/{WS}/collab/{ROW}"));
                then.status(200).json_body(ok(json!({"doc_state": state})));
            })
            .await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        client.set_access_token(Some("MADE-UP-ACCESS".into())).await;
        appf_core::collab_edit::fetch_collab_doc(&client, WS, ROW, 0)
            .await
            .expect("fetched")
    })
}

#[test]
fn normal_document_remove_drops_the_block_its_nested_blocks_lists_and_texts_as_before() {
    let doc = normal_doc();
    let removed = remove_blocks(&doc, &ids(&["b1", "b3"])).expect("removed");
    assert_eq!(removed, ["b1", "n1", "b3"]);
    assert_eq!(children(&doc, "c_page"), ["b2"]);
    for id in ["b1", "n1", "b3"] {
        assert_eq!(kind_at(&doc, &["blocks"], id), "");
        assert_eq!(kind_at(&doc, &["meta", "children_map"], &format!("c_{id}")), "");
        assert_eq!(kind_at(&doc, &["meta", "text_map"], &format!("t_{id}")), "");
    }
    assert_eq!(text(&doc, "t_b2"), "two");
    assert!(children(&doc, "c_b2").is_empty());

    let err = remove_blocks(&doc, &ids(&["b1"])).expect_err("already removed");
    assert!(err.to_string().contains("is not in this document"), "{err}");
    let err = remove_blocks(&doc, &ids(&["page"])).expect_err("the page itself");
    assert!(err.to_string().contains("the page block itself"), "{err}");
}

#[test]
fn normal_document_remove_matches_a_block_id_stored_as_a_number_as_before() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    let mut txn = doc.transact_mut();
    add_paragraph(&parts, &mut txn, "7", "seven");
    let page = add_children(&parts, &mut txn, "c_page", &["b0"]);
    page.push_back(&mut txn, In::from(Any::from(7i64)));
    drop(txn);
    assert_eq!(remove_blocks(&doc, &ids(&["7"])).expect("removed"), ["7"]);
    assert_eq!(children(&doc, "c_page"), ["b0"]);
}

fn text_spec() -> BlockSpec {
    BlockSpec::with_text("paragraph", json!({}), vec![DeltaOp::plain("fresh")])
}

#[test]
fn insert_refuses_a_text_map_that_is_an_array_nested_50_000_deep_and_writes_nothing() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    {
        let mut txn = doc.transact_mut();
        add_children(&parts, &mut txn, "c_page", &[]);
        put_deep_array(&mut txn, &parts.meta, "text_map");
    }
    let before = state_vector(&doc);
    let err = insert_tree(&doc, &text_spec(), None).expect_err("refused");
    refused_without_a_write(&doc, &before, &err);
    assert_eq!(kind_at(&doc, &["meta"], "text_map"), "<array>");
    assert!(children(&doc, "c_page").is_empty());
}

#[test]
fn normal_document_without_a_text_map_gets_one_on_insert_as_before() {
    let doc = Doc::new();
    let parts = skeleton(&doc);
    {
        let mut txn = doc.transact_mut();
        add_children(&parts, &mut txn, "c_page", &[]);
        parts.meta.insert(&mut txn, "text_map", In::Any(Any::Null));
    }
    let (id, at) = insert_tree(&doc, &text_spec(), None).expect("inserted");
    assert_eq!(at, 0);
    assert_eq!(text(&doc, &id), "fresh");
    assert_eq!(children(&doc, "c_page"), [id]);
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

fn row_flag_key() -> String {
    uuid::Uuid::new_v5(
        &uuid::Uuid::parse_str(ROW).expect("row id"),
        b"is_document_empty",
    )
    .to_string()
}

async fn mark_row(state: Vec<u8>) -> (appf_core::Result<()>, usize) {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}"));
            then.status(200).json_body(ok(json!({"doc_state": state})));
        })
        .await;
    let pushed = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/web-update"));
            then.status(200).json_body(ok(json!(null)));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;
    let ctx = Ctx::for_test(client, true, Some(WS.into()));
    let outcome = mark_row_body_filled(&ctx, WS, &format!("row:{ROW}")).await;
    (outcome, pushed.calls_async().await)
}

fn row_doc(spoil: impl FnOnce(&MapRef, &mut TransactionMut)) -> Vec<u8> {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let row = root.insert(&mut txn, "data", MapPrelim::default());
        row.insert(&mut txn, "id", ROW);
        spoil(&root, &mut txn);
    }
    full_state(&doc)
}

fn refused_without_a_push(outcome: appf_core::Result<()>, pushes: usize) {
    let err = outcome.expect_err("refused");
    let message = err.to_string();
    assert!(message.contains("a form that appf does not overwrite"), "{message}");
    assert!(message.contains("The change to the body of row"), "{message}");
    assert!(message.contains("Do not run the command again"), "{message}");
    assert!(!message.contains(UNCHANGED), "{message}");
    assert_eq!(pushes, 0);
}

#[tokio::test]
async fn row_flag_refuses_a_meta_that_is_an_array_nested_50_000_deep_and_pushes_nothing() {
    let state = row_doc(|root, txn| put_deep_array(txn, root, "meta"));
    let (outcome, pushes) = mark_row(state).await;
    refused_without_a_push(outcome, pushes);
}

#[tokio::test]
async fn row_flag_refuses_a_flag_that_is_a_map_nested_50_000_deep_and_pushes_nothing() {
    let key = row_flag_key();
    let state = row_doc(|root, txn| {
        let meta = root.insert(txn, "meta", MapPrelim::default());
        put_deep_map(txn, &meta, &key);
    });
    let (outcome, pushes) = mark_row(state).await;
    refused_without_a_push(outcome, pushes);
}

#[tokio::test]
async fn normal_row_gets_the_filled_flag_pushed_once_and_a_set_flag_pushes_nothing_as_before() {
    let (outcome, pushes) = mark_row(row_doc(|_, _| {})).await;
    outcome.expect("marked");
    assert_eq!(pushes, 1);

    let key = row_flag_key();
    let (outcome, pushes) = mark_row(row_doc(|root, txn| {
        let meta = root.insert(txn, "meta", MapPrelim::default());
        meta.insert(txn, key.as_str(), true);
    }))
    .await;
    outcome.expect("marked");
    assert_eq!(pushes, 1);

    let (outcome, pushes) = mark_row(row_doc(|root, txn| {
        let meta = root.insert(txn, "meta", MapPrelim::default());
        meta.insert(txn, key.as_str(), false);
    }))
    .await;
    outcome.expect("already marked");
    assert_eq!(pushes, 0);
}
