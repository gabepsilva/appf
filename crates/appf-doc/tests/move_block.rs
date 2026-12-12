use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use appf_core::collab::{decode_document, Document};
use appf_core::delta::DeltaOp;
use appf_core::{AppFlowyClient, Ctx};
use appf_doc::edit::{all_blocks, dangling_ids};
use appf_doc::modify::{self, move_block, Moved, Place};
use httpmock::prelude::*;
use serde_json::{json, Map as JsonMap, Value};
use yrs::types::text::TextPrelim;
use yrs::types::Attrs;
use yrs::updates::decoder::Decode;
use yrs::{
    Any, ArrayPrelim, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, StateVector, Text, Transact,
    Update,
};

const WS: &str = "11111111-1111-1111-1111-111111111111";
const DOC: &str = "22222222-2222-2222-2222-222222222222";

fn empty_map() -> MapPrelim {
    MapPrelim::from_iter(Vec::<(&str, In)>::new())
}

fn block(id: &str, ty: &str, parent: &str, data: &str, ext: Option<&str>) -> MapPrelim {
    MapPrelim::from_iter(vec![
        ("id", In::from(id)),
        ("ty", In::from(ty)),
        ("parent", In::from(parent)),
        ("children", In::from(format!("k-{id}"))),
        ("data", In::from(data)),
        ("external_id", ext.map_or(In::Any(Any::Null), In::from)),
        ("external_type", ext.map_or(In::Any(Any::Null), |_| In::from("text"))),
    ])
}

const SAMPLE: [(&str, &str, &str, &str, Option<&str>); 13] = [
    ("head", "heading", "page", r#"{"level":2}"#, Some("Title")),
    ("p1", "paragraph", "page", "{}", Some("First")),
    ("p2", "paragraph", "page", "{}", Some("Second")),
    ("todo", "todo_list", "page", r#"{"checked":true}"#, Some("Task")),
    ("fruit", "bulleted_list", "page", "{}", Some("Fruit")),
    ("apple", "bulleted_list", "fruit", "{}", Some("Apple")),
    ("seed", "bulleted_list", "apple", "{}", Some("Seed")),
    ("pear", "bulleted_list", "fruit", "{}", Some("Pear")),
    ("veg", "bulleted_list", "page", "{}", Some("Vegetables")),
    ("carrot", "bulleted_list", "veg", "{}", Some("Carrot")),
    ("pic", "image", "page", r#"{"url":"https://example.com/a.png"}"#, None),
    ("cols", "simple_columns", "page", "{}", None),
    ("col", "simple_column", "cols", "{}", None),
];

fn kids_of(id: &str) -> Vec<&'static str> {
    match id {
        "page" => vec!["head", "p1", "p2", "todo", "fruit", "veg", "pic", "cols"],
        "fruit" => vec!["apple", "pear"],
        "apple" => vec!["seed"],
        "veg" => vec!["carrot"],
        "cols" => vec!["col"],
        "col" => vec!["only"],
        _ => vec![],
    }
}

fn sample_doc() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let cm = meta.insert(&mut txn, "children_map", empty_map());
    let tm = meta.insert(&mut txn, "text_map", empty_map());
    blocks.insert(&mut txn, "page", block("page", "page", "", "{}", None));
    let only = ("only", "paragraph", "col", "{}", Some("Alone"));
    for (id, ty, parent, data, text) in SAMPLE.into_iter().chain([only]) {
        let ext = text.map(|_| format!("t-{id}"));
        blocks.insert(&mut txn, id, block(id, ty, parent, data, ext.as_deref()));
        if let (Some(ext), Some(text)) = (&ext, text) {
            tm.insert(&mut txn, ext.as_str(), TextPrelim::new(text));
        }
        let kids: Vec<In> = kids_of(id).into_iter().map(In::from).collect();
        cm.insert(&mut txn, format!("k-{id}"), ArrayPrelim::from(kids));
    }
    let kids: Vec<In> = kids_of("page").into_iter().map(In::from).collect();
    cm.insert(&mut txn, "k-page", ArrayPrelim::from(kids));
    drop(txn);
    doc
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

fn decoded(doc: &Doc) -> Document {
    decode_document(&full_state(doc)).expect("decode")
}

fn document_part(doc: &Doc, key: &str) -> MapRef {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let Some(Out::YMap(document)) = root.get(&txn, "document") else { panic!("document") };
    let Some(Out::YMap(part)) = document.get(&txn, key) else { panic!("{key}") };
    part
}

fn field(doc: &Doc, id: &str, key: &str) -> Option<String> {
    let blocks = document_part(doc, "blocks");
    let txn = doc.transact();
    let Some(Out::YMap(block)) = blocks.get(&txn, id) else { panic!("block {id}") };
    match block.get(&txn, key) {
        Some(Out::Any(Any::String(s))) => Some(s.to_string()),
        _ => None,
    }
}

fn kids(document: &Document, id: &str) -> Vec<String> {
    document.children_map[document.blocks[id].children.as_str()].clone()
}

fn text_of(document: &Document, id: &str) -> Vec<DeltaOp> {
    let key = document.blocks[id].external_id.as_deref().expect("a text id");
    document.text_map[key].clone()
}

fn new_ids(moved: &Moved) -> HashMap<String, String> {
    moved.ids.iter().cloned().collect()
}

fn assert_whole(doc: &Doc, document: &Document) {
    assert!(dangling_ids(document).is_empty());
    let listed = all_blocks(document);
    assert_eq!(listed.len() + 1, document.blocks.len(), "every block is in the tree once");
    assert_eq!(document.children_map.len(), document.blocks.len(), "no child list is left over");
    for row in &listed {
        assert_eq!(field(doc, &row.id, "parent").as_deref(), Some(row.parent.as_str()));
        assert_eq!(field(doc, &row.id, "id").as_deref(), Some(row.id.as_str()));
    }
    for key in document.text_map.keys() {
        let used = document.blocks.values().any(|b| b.external_id.as_deref() == Some(key.as_str()));
        assert!(used, "text {key} belongs to no block");
    }
}

fn swapped(list: &[&str], ids: &HashMap<String, String>) -> Vec<String> {
    list.iter().map(|id| ids.get(*id).cloned().unwrap_or_else(|| id.to_string())).collect()
}

fn refused(doc: &Doc, id: &str, place: Place) -> String {
    let before = full_state(doc);
    let message = move_block(doc, id, &place).unwrap_err().to_string();
    assert_eq!(full_state(doc), before, "a refusal must leave the document as it was");
    assert!(message.contains("Nothing was changed."), "{message}");
    message
}

#[test]
fn top_puts_the_block_first_on_the_page_under_a_new_id() {
    let doc = sample_doc();
    let before = decoded(&doc);
    let moved = move_block(&doc, "p2", &Place::Top).unwrap();
    assert!(moved.changed);
    assert_eq!((moved.parent.as_str(), moved.index), ("page", 0));
    assert_eq!(moved.ids, vec![("p2".to_string(), moved.block_id.clone())]);
    assert_ne!(moved.block_id, "p2");
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    let ids = new_ids(&moved);
    assert_eq!(
        kids(&after, "page"),
        swapped(&["p2", "head", "p1", "todo", "fruit", "veg", "pic", "cols"], &ids)
    );
    assert!(!after.blocks.contains_key("p2"));
    assert!(!after.text_map.contains_key("t-p2"));
    assert!(!after.children_map.contains_key("k-p2"));
    let copy = &after.blocks[moved.block_id.as_str()];
    assert_eq!(copy.ty, "paragraph");
    assert_eq!(copy.external_id.as_deref(), Some(moved.block_id.as_str()));
    assert_eq!(copy.children, moved.block_id);
    assert_eq!(field(&doc, &moved.block_id, "external_type").as_deref(), Some("text"));
    assert_eq!(text_of(&after, &moved.block_id), vec![DeltaOp::plain("Second")]);
    for (id, entry) in &before.blocks {
        if id != "p2" {
            assert_eq!(&after.blocks[id], entry, "block {id} must not change");
        }
    }
}

#[test]
fn bottom_moves_a_block_with_everything_inside_it() {
    let doc = sample_doc();
    let moved = move_block(&doc, "fruit", &Place::Bottom).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("page", 7));
    let ids = new_ids(&moved);
    assert_eq!(ids.len(), 4);
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(
        kids(&after, "page"),
        swapped(&["head", "p1", "p2", "todo", "veg", "pic", "cols", "fruit"], &ids)
    );
    assert_eq!(kids(&after, &ids["fruit"]), swapped(&["apple", "pear"], &ids));
    assert_eq!(kids(&after, &ids["apple"]), swapped(&["seed"], &ids));
    assert_eq!(text_of(&after, &ids["fruit"]), vec![DeltaOp::plain("Fruit")]);
    assert_eq!(text_of(&after, &ids["seed"]), vec![DeltaOp::plain("Seed")]);
    assert_eq!(field(&doc, &ids["seed"], "parent"), Some(ids["apple"].clone()));
    for old in ["fruit", "apple", "seed", "pear"] {
        assert!(!after.blocks.contains_key(old), "{old} must be gone");
        assert!(!after.text_map.contains_key(format!("t-{old}").as_str()));
    }
}

#[test]
fn into_makes_the_block_the_last_child_of_the_target() {
    let doc = sample_doc();
    let moved = move_block(&doc, "pear", &Place::Into("veg".into())).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("veg", 1));
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(kids(&after, "veg"), vec!["carrot".to_string(), moved.block_id.clone()]);
    assert_eq!(kids(&after, "fruit"), vec!["apple".to_string()]);
    assert_eq!(field(&doc, &moved.block_id, "parent").as_deref(), Some("veg"));
    assert_eq!(text_of(&after, &moved.block_id), vec![DeltaOp::plain("Pear")]);
}

#[test]
fn before_and_after_place_the_block_beside_the_named_block() {
    let doc = sample_doc();
    let moved = move_block(&doc, "todo", &Place::Before("p1".into())).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("page", 1));
    let todo = moved.block_id;
    let after = decoded(&doc);
    assert_eq!(after.blocks[todo.as_str()].data, json!({"checked": true}));
    assert_eq!(after.blocks[todo.as_str()].ty, "todo_list");
    assert_eq!(kids(&after, "page")[..4], ["head".into(), todo.clone(), "p1".into(), "p2".into()]);

    let moved = move_block(&doc, "head", &Place::After("p2".into())).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("page", 3), "the index counts the block as gone from its old place");
    let head = moved.block_id;
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(kids(&after, "page")[..4], [todo.clone(), "p1".into(), "p2".into(), head.clone()]);
    assert_eq!(after.blocks[head.as_str()].data, json!({"level": 2}));

    let moved = move_block(&doc, "p1", &Place::After("carrot".into())).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("veg", 1));
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(kids(&after, "veg"), vec!["carrot".to_string(), moved.block_id]);
}

#[test]
fn a_block_without_text_moves_and_gets_no_text_entry() {
    let doc = sample_doc();
    let texts = decoded(&doc).text_map.len();
    let moved = move_block(&doc, "pic", &Place::Top).unwrap();
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    let copy = &after.blocks[moved.block_id.as_str()];
    assert_eq!(copy.ty, "image");
    assert_eq!(copy.external_id, None);
    assert_eq!(copy.data, json!({"url": "https://example.com/a.png"}));
    assert_eq!(after.text_map.len(), texts);
}

#[test]
fn formatting_and_fields_appf_does_not_know_are_copied() {
    let doc = sample_doc();
    {
        let blocks = document_part(&doc, "blocks");
        let texts = {
            let meta = document_part(&doc, "meta");
            let txn = doc.transact();
            let Some(Out::YMap(texts)) = meta.get(&txn, "text_map") else { panic!("text_map") };
            texts
        };
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(block)) = blocks.get(&txn, "p1") else { panic!("p1") };
        block.insert(&mut txn, "last_modified", 1_700_000_000_i64);
        let Some(Out::YText(text)) = texts.get(&txn, "t-p1") else { panic!("text") };
        text.format(&mut txn, 0, 3, Attrs::from([(Arc::from("bold"), Any::Bool(true))]));
        let reference = Attrs::from([(
            Arc::from("reference"),
            Any::from(r#"{"blockIds":["p1","head"],"number":1}"#),
        )]);
        text.insert_with_attributes(&mut txn, 5, "[1]", reference);
    }
    let moved = move_block(&doc, "p1", &Place::Bottom).unwrap();
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    let bold: JsonMap<String, Value> = [("bold".to_string(), json!(true))].into_iter().collect();
    let text = text_of(&after, &moved.block_id);
    assert_eq!(text[0], DeltaOp::with_attributes("Fir", bold));
    assert_eq!(text[1], DeltaOp::plain("st"));
    assert_eq!(text[2].insert, "[1]");
    let reference = text[2].attributes.as_ref().and_then(|a| a.get("reference")).and_then(Value::as_str);
    let reference: Value = serde_json::from_str(reference.expect("a reference")).unwrap();
    assert_eq!(reference, json!({"blockIds": [moved.block_id, "head"], "number": 1}));
    let blocks = document_part(&doc, "blocks");
    let txn = doc.transact();
    let Some(Out::YMap(copy)) = blocks.get(&txn, moved.block_id.as_str()) else { panic!("copy") };
    let stamp = copy.get(&txn, "last_modified").map(|value| value.to_string(&txn));
    assert_eq!(stamp.as_deref(), Some("1700000000"));
}

#[test]
fn a_move_to_the_place_the_block_is_in_changes_nothing() {
    let doc = sample_doc();
    let before = full_state(&doc);
    for place in [
        Place::Top,
        Place::Before("p1".into()),
    ] {
        let moved = move_block(&doc, "head", &place).unwrap();
        assert!(!moved.changed);
        assert_eq!((moved.block_id.as_str(), moved.parent.as_str(), moved.index), ("head", "page", 0));
    }
    assert!(!move_block(&doc, "p1", &Place::After("head".into())).unwrap().changed);
    assert!(!move_block(&doc, "cols", &Place::Bottom).unwrap().changed);
    assert!(!move_block(&doc, "pear", &Place::Into("fruit".into())).unwrap().changed);
    assert_eq!(full_state(&doc), before);
}

#[test]
fn the_page_block_is_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "page", Place::Bottom);
    assert!(message.contains("is the page itself; it cannot be moved"), "{message}");
    assert!(message.contains("`appf page move <PATH> <NEW_PARENT_PATH>`"), "{message}");
}

#[test]
fn a_move_into_itself_or_into_a_block_inside_it_is_refused() {
    let doc = sample_doc();
    for place in [
        Place::Into("fruit".into()),
        Place::Into("apple".into()),
        Place::Into("seed".into()),
        Place::Before("seed".into()),
        Place::After("apple".into()),
    ] {
        let message = refused(&doc, "fruit", place);
        assert!(message.contains("cannot move into itself or into a block inside it"), "{message}");
        assert!(message.contains("`appf doc blocks <PATH> --all`"), "{message}");
    }
}

#[test]
fn before_or_after_itself_and_beside_the_page_are_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "p1", Place::Before("p1".into()));
    assert!(message.contains("cannot go before or after itself"), "{message}");
    let message = refused(&doc, "p1", Place::After("page".into()));
    assert!(message.contains("Use --top or --bottom"), "{message}");
}

#[test]
fn unknown_ids_are_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "nope", Place::Top);
    assert!(message.contains("Block nope is not in this document"), "{message}");
    let message = refused(&doc, "p1", Place::Into("nope".into()));
    assert!(message.contains("Block nope is not in this document"), "{message}");
    let message = refused(&doc, "p1", Place::Before("nope".into()));
    assert!(message.contains("Block nope is not in this document"), "{message}");
}

#[test]
fn a_target_that_holds_no_blocks_is_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "p1", Place::Into("head".into()));
    assert!(message.contains("is a heading block; blocks do not go inside it"), "{message}");
    assert!(message.contains("Use `--before head` or `--after head` instead."), "{message}");
    let message = refused(&doc, "p1", Place::Into("pic".into()));
    assert!(message.contains("is a image block; blocks do not go inside it"), "{message}");
    let message = refused(&doc, "p1", Place::Before("col".into()));
    assert!(message.contains("sits inside a simple_columns block"), "{message}");
    assert!(message.contains("Use `--before cols` or `--after cols` instead."), "{message}");
}

#[test]
fn fixed_parts_and_the_only_block_of_a_column_are_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "col", Place::Top);
    assert!(message.contains("a fixed part of a table or of columns"), "{message}");
    assert!(message.contains("`appf doc move-block <PATH> cols`"), "{message}");
    let message = refused(&doc, "only", Place::Top);
    assert!(message.contains("the only block of its column"), "{message}");
    assert!(message.contains("`appf doc move-block <PATH> <OTHER_ID> --into col`"), "{message}");
    let moved = move_block(&doc, "p1", &Place::Into("col".into())).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("col", 1));
    move_block(&doc, "only", &Place::Top).unwrap();
    assert_whole(&doc, &decoded(&doc));
}

#[test]
fn a_block_that_holds_a_shared_value_is_refused() {
    let doc = sample_doc();
    {
        let blocks = document_part(&doc, "blocks");
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(block)) = blocks.get(&txn, "seed") else { panic!("seed") };
        block.insert(&mut txn, "extra", MapPrelim::from_iter(vec![("k", In::from("v"))]));
    }
    let before = full_state(&doc);
    assert!(move_block(&doc, "fruit", &Place::Bottom).is_err());
    assert_eq!(full_state(&doc), before);
}

#[test]
fn all_blocks_lists_nested_blocks_with_depth_parent_and_place() {
    let rows = all_blocks(&decoded(&sample_doc()));
    let got: Vec<(usize, usize, &str, &str, &str)> = rows
        .iter()
        .map(|r| (r.depth, r.index, r.id.as_str(), r.ty.as_str(), r.parent.as_str()))
        .collect();
    assert_eq!(
        got[4..10],
        [
            (0, 4, "fruit", "bulleted_list", "page"),
            (1, 0, "apple", "bulleted_list", "fruit"),
            (2, 0, "seed", "bulleted_list", "apple"),
            (1, 1, "pear", "bulleted_list", "fruit"),
            (0, 5, "veg", "bulleted_list", "page"),
            (1, 0, "carrot", "bulleted_list", "veg"),
        ]
    );
    assert_eq!(rows.len(), 14);
    assert_eq!(rows[5].preview, "Apple");
}

async fn ctx_for(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

async fn mock_collab_get(server: &MockServer, doc: &Doc) {
    let bytes = full_state(doc);
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}"))
                .query_param("collab_type", "0");
            then.status(200).json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
}

async fn mock_web_update(server: &MockServer) -> Arc<Mutex<Vec<Value>>> {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let keep = bodies.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}/web-update"))
                .is_true(move |req| {
                    if let Ok(v) = serde_json::from_slice::<Value>(req.body().as_ref()) {
                        keep.lock().unwrap().push(v);
                    }
                    true
                });
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    bodies
}

fn apply_pushed(original: &Doc, body: &Value) -> Doc {
    assert_eq!(body["collab_type"], 0);
    let bytes: Vec<u8> = body["doc_state"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_u64().unwrap() as u8)
        .collect();
    let copy = Doc::new();
    let mut txn = copy.transact_mut();
    txn.apply_update(Update::decode_v1(&full_state(original)).unwrap()).unwrap();
    txn.apply_update(Update::decode_v1(&bytes).unwrap()).unwrap();
    drop(txn);
    copy
}

#[tokio::test]
async fn move_block_pushes_one_update_and_reports_the_new_ids() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let out = modify::move_to(&ctx, DOC, "apple", &Place::Into("veg".into())).await.unwrap();
    assert_eq!(out["moved"], true);
    assert_eq!(out["old_block_id"], "apple");
    assert_eq!(out["parent"], "veg");
    assert_eq!(out["index"], 1);
    let apple = out["ids"]["apple"].as_str().unwrap().to_string();
    let seed = out["ids"]["seed"].as_str().unwrap().to_string();
    assert_eq!(out["block_id"], apple.as_str());
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    let pushed = apply_pushed(&original, &bodies[0]);
    let after = decoded(&pushed);
    assert_whole(&pushed, &after);
    assert_eq!(kids(&after, "veg"), vec!["carrot".to_string(), apple.clone()]);
    assert_eq!(kids(&after, &apple), vec![seed.clone()]);
    assert_eq!(kids(&after, "fruit"), vec!["pear".to_string()]);
    assert_eq!(text_of(&after, &seed), vec![DeltaOp::plain("Seed")]);
    assert!(!after.blocks.contains_key("apple") && !after.blocks.contains_key("seed"));
}

#[tokio::test]
async fn a_refused_move_and_a_move_to_the_same_place_send_no_update() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let err = modify::move_to(&ctx, DOC, "fruit", &Place::Into("seed".into())).await.unwrap_err();
    assert!(err.to_string().contains("cannot move into itself"), "{err}");
    let out = modify::move_to(&ctx, DOC, "head", &Place::Top).await.unwrap();
    assert_eq!(out["moved"], false);
    assert_eq!(out["block_id"], "head");
    assert!(bodies.lock().unwrap().is_empty());
}
