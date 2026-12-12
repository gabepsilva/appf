//! Offline tests for the document commands: pure Yjs edits, and the
//! requests each command sends, against an httpmock server.

use std::path::Path;
use std::sync::{Arc, Mutex};

use appf_core::collab::decode_document;
use appf_core::{AppFlowyClient, Ctx};
use appf_doc::edit::{dangling_ids, insert_media_block, remove_blocks, top_level_blocks};
use appf_doc::ops::{self, Source};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::updates::decoder::Decode;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact, Update};

const WS: &str = "11111111-1111-1111-1111-111111111111";
const DOC: &str = "22222222-2222-2222-2222-222222222222";

fn empty_map() -> MapPrelim {
    MapPrelim::from_iter(Vec::<(&str, In)>::new())
}

fn block(id: &str, ty: &str, parent: &str, children: &str, ext: Option<&str>) -> MapPrelim {
    MapPrelim::from_iter(vec![
        ("id", In::from(id)),
        ("ty", In::from(ty)),
        ("parent", In::from(parent)),
        ("children", In::from(children)),
        ("data", In::from("{}")),
        ("external_id", ext.map_or(In::Any(Any::Null), In::from)),
        ("external_type", ext.map_or(In::Any(Any::Null), |_| In::from("text"))),
    ])
}

/// page → [p1 "First", p2 "Second" → [p3 "Inside"], p4 "Last"]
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
    blocks.insert(&mut txn, "page", block("page", "page", "", "page", None));
    for (id, kids, text, parent) in [
        ("p1", "k1", "First", "page"),
        ("p2", "k2", "Second", "page"),
        ("p3", "k3", "Inside", "p2"),
        ("p4", "k4", "Last", "page"),
    ] {
        let ext = format!("t{id}");
        blocks.insert(&mut txn, id, block(id, "paragraph", parent, kids, Some(&ext)));
        tm.insert(&mut txn, ext.as_str(), TextPrelim::new(text));
        let list: Vec<In> = if id == "p2" { vec![In::from("p3")] } else { vec![] };
        cm.insert(&mut txn, kids, ArrayPrelim::from(list));
    }
    cm.insert(
        &mut txn,
        "page",
        ArrayPrelim::from(vec![In::from("p1"), In::from("p2"), In::from("p4")]),
    );
    drop(txn);
    doc
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

fn decoded(doc: &Doc) -> appf_core::collab::Document {
    decode_document(&full_state(doc)).expect("decode")
}

fn root_ids(doc: &Doc) -> Vec<String> {
    top_level_blocks(&decoded(doc)).into_iter().map(|r| r.id).collect()
}

#[test]
fn blocks_lists_top_level_in_order_with_preview() {
    let rows = top_level_blocks(&decoded(&sample_doc()));
    let got: Vec<(usize, &str, &str, &str)> = rows
        .iter()
        .map(|r| (r.index, r.id.as_str(), r.ty.as_str(), r.preview.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            (0, "p1", "paragraph", "First"),
            (1, "p2", "paragraph", "Second"),
            (2, "p4", "paragraph", "Last"),
        ]
    );
}

#[test]
fn rm_block_leaves_no_dangling_id() {
    let doc = sample_doc();
    let removed = remove_blocks(&doc, &["p2".to_string(), "p1".to_string()]).expect("remove");
    // p2's child p3 goes with it.
    assert_eq!(removed, vec!["p2", "p3", "p1"]);
    let d = decoded(&doc);
    assert_eq!(root_ids(&doc), vec!["p4"]);
    assert!(dangling_ids(&d).is_empty(), "{:?}", dangling_ids(&d));
    for gone in ["p1", "p2", "p3"] {
        assert!(!d.blocks.contains_key(gone), "{gone} still in blocks");
    }
    for gone in ["k1", "k2", "k3"] {
        assert!(!d.children_map.contains_key(gone), "{gone} still in children_map");
    }
    for gone in ["tp1", "tp2", "tp3"] {
        assert!(!d.text_map.contains_key(gone), "{gone} still in text_map");
    }
    // No child list anywhere still names a removed block.
    assert!(d.children_map.values().flatten().all(|id| id == "p4"));
}

#[test]
fn rm_block_unknown_id_changes_nothing() {
    let doc = sample_doc();
    let before = full_state(&doc);
    let err = remove_blocks(&doc, &["p1".to_string(), "nope".to_string()]).unwrap_err();
    assert!(err.to_string().contains("nope"), "{err}");
    assert_eq!(full_state(&doc), before);
    assert!(remove_blocks(&doc, &["page".to_string()]).is_err());
}

#[test]
fn media_block_goes_at_index_or_end() {
    let doc = sample_doc();
    let (end_id, at) = insert_media_block(&doc, "video", &json!({"url": "u"}), None).unwrap();
    assert_eq!(at, 3);
    let (top_id, at) = insert_media_block(&doc, "image", &json!({"url": "i"}), Some(0)).unwrap();
    assert_eq!(at, 0);
    let (_, at) = insert_media_block(&doc, "video", &json!({}), Some(99)).unwrap();
    assert_eq!(at, 5);
    let d = decoded(&doc);
    let ids = root_ids(&doc);
    assert_eq!(ids[0], top_id);
    assert_eq!(ids[4], end_id);
    let video = &d.blocks[&end_id];
    assert_eq!(video.ty, "video");
    assert_eq!(video.children, end_id);
    assert_eq!(video.data, json!({"url": "u"}));
    assert_eq!(d.children_map[&end_id], Vec::<String>::new());
    assert!(dangling_ids(&d).is_empty());
}

// ---------------------------------------------------------------- httpmock

async fn ctx_for(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

/// Mock the collab GET with the sample document.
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

/// Mock the web-update POST and keep each body it gets.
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

/// Apply a pushed web-update body to a copy of the original document.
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
async fn video_url_pushes_a_video_block_at_the_end() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;

    let out = ops::insert_media(
        &ctx,
        DOC,
        "video",
        Source::Url("https://example.com/clips/demo.mp4?x=1"),
        None,
        None,
    )
    .await
    .expect("video");
    let block_id = out["block_id"].as_str().unwrap().to_string();

    let bodies = bodies.lock().unwrap().clone();
    let after = apply_pushed(&original, bodies.last().expect("a web-update"));
    let d = decoded(&after);
    assert_eq!(root_ids(&after), vec!["p1", "p2", "p4", &block_id]);
    let data = &d.blocks[&block_id].data;
    assert_eq!(data["url"], "https://example.com/clips/demo.mp4?x=1");
    assert_eq!(data["name"], "demo.mp4");
    assert_eq!(data["url_type"], "network");
    assert_eq!(data["video_type"], 2);
    assert!(data["uploaded_at"].as_i64().unwrap() > 0);
    assert!(dangling_ids(&d).is_empty());
}

#[tokio::test]
async fn video_file_uploads_then_links_the_raw_file_id() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    // A file id with characters a percent-encoder would change.
    let file_id = "Ab-_c=.mp4";
    let put = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/file_storage/{WS}/v1/blob/{DOC}"))
                .header("content-type", "video/mp4");
            then.status(200).json_body(ok(json!({"file_id": file_id})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tiny.mp4");
    std::fs::write(&file, b"0123456789").unwrap();

    let out = ops::insert_media(&ctx, DOC, "video", Source::File(&file), Some("Clip"), Some(1))
        .await
        .expect("video upload");
    put.assert_async().await;
    let block_id = out["block_id"].as_str().unwrap().to_string();

    let bodies = bodies.lock().unwrap().clone();
    let after = apply_pushed(&original, &bodies[0]);
    assert_eq!(root_ids(&after), vec!["p1", &block_id, "p2", "p4"]);
    let data = &decoded(&after).blocks[&block_id].data;
    let want = format!("{}/api/file_storage/{WS}/v1/blob/{DOC}/{file_id}", server.base_url());
    assert_eq!(data["url"], want);
    assert_eq!(data["name"], "Clip");
    assert_eq!(data["file_size"], 10);
    assert_eq!(data["url_type"], "cloud");
    assert_eq!(data["video_type"], 1);
    assert_eq!(data["upload_error"], false);
    assert_eq!(data["upload_error_code"], Value::Null);
}

#[tokio::test]
async fn image_url_pushes_an_image_block() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let out = ops::insert_media(&ctx, DOC, "image", Source::Url("https://example.com/a.png"), None, Some(0))
        .await
        .unwrap();
    let id = out["block_id"].as_str().unwrap().to_string();
    let after = apply_pushed(&original, &bodies.lock().unwrap()[0]);
    let d = decoded(&after);
    assert_eq!(root_ids(&after)[0], id);
    assert_eq!(d.blocks[&id].ty, "image");
    assert_eq!(d.blocks[&id].data["url"], "https://example.com/a.png");
    assert_eq!(d.blocks[&id].data["image_type"], 2);
}

#[tokio::test]
async fn video_rejects_a_missing_file_before_any_request() {
    let server = MockServer::start_async().await;
    let ctx = ctx_for(&server).await;
    let err = ops::insert_media(&ctx, DOC, "video", Source::File(Path::new("/no/such.mp4")), None, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("No file"), "{err}");
}

#[tokio::test]
async fn rm_block_pushes_an_update_with_no_dangling_id() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let out = ops::remove(&ctx, DOC, &["p2".to_string()]).await.unwrap();
    assert_eq!(out["removed"], json!(["p2", "p3"]));
    let after = apply_pushed(&original, &bodies.lock().unwrap()[0]);
    let d = decoded(&after);
    assert_eq!(root_ids(&after), vec!["p1", "p4"]);
    assert!(dangling_ids(&d).is_empty());
    assert!(!d.blocks.contains_key("p2") && !d.blocks.contains_key("p3"));
}

#[tokio::test]
async fn get_markdown_and_blocks_decode_the_collab() {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &sample_doc()).await;
    let ctx = ctx_for(&server).await;
    let md = ops::get_markdown(&ctx, DOC).await.unwrap();
    assert_eq!(md["markdown"], "First\n\nSecond\n\nInside\n\nLast\n");
    let blocks = ops::blocks(&ctx, DOC).await.unwrap();
    assert_eq!(blocks["blocks"][1], json!({"index": 1, "id": "p2", "type": "paragraph", "preview": "Second"}));
    assert_eq!(blocks["dangling_ids"], json!([]));
}

#[tokio::test]
async fn get_json_calls_the_json_endpoint() {
    let server = MockServer::start_async().await;
    let m = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}/json"))
                .query_param("collab_type", "0");
            then.status(200).json_body(ok(json!({"collab": {"document": {"page_id": "x"}}})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = ops::get_json(&ctx, DOC).await.unwrap();
    m.assert_async().await;
    assert_eq!(out["collab"]["document"]["page_id"], "x");
}

#[tokio::test]
async fn append_sends_one_call_per_block_in_order() {
    let server = MockServer::start_async().await;
    let path = format!("/api/workspace/{WS}/page-view/{DOC}/append-block");
    let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let keep = bodies.clone();
    let m = server
        .mock_async(|when, then| {
            when.method(POST).path(path.as_str()).is_true(move |req| {
                if let Ok(v) = serde_json::from_slice::<Value>(req.body().as_ref()) {
                    keep.lock().unwrap().push(v);
                }
                true
            });
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = ops::append(&ctx, DOC, "# Title\n\nHello **there**\n\n- a\n  - b\n  - c\n")
        .await
        .unwrap();
    assert_eq!(out["block_count"], 3);
    m.assert_calls_async(3).await;
    let bodies = bodies.lock().unwrap().clone();
    let types: Vec<&str> = bodies
        .iter()
        .map(|b| b["blocks"][0]["type"].as_str().unwrap())
        .collect();
    assert_eq!(types, vec!["heading", "paragraph", "bulleted_list"]);
    // Children go out in order (server 0.22.6 keeps their order).
    let kids: Vec<&str> = bodies[2]["blocks"][0]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["data"]["delta"][0]["insert"].as_str().unwrap())
        .collect();
    assert_eq!(kids, vec!["b", "c"]);
}

#[tokio::test]
async fn append_rejects_empty_content() {
    let server = MockServer::start_async().await;
    let ctx = ctx_for(&server).await;
    assert!(ops::append(&ctx, DOC, "  \n").await.is_err());
}

#[tokio::test]
async fn save_creates_a_page_with_blocks() {
    let server = MockServer::start_async().await;
    let parent = "33333333-3333-3333-3333-333333333333";
    let m = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/page-view"))
                .json_body_includes(
                    json!({"parent_view_id": parent, "layout": 0, "name": "Notes"}).to_string(),
                )
                .json_body_includes(
                    json!({"page_data": {"type": "page", "children": [
                        {"type": "paragraph", "data": {"delta": [{"insert": "hi"}]}}
                    ]}})
                    .to_string(),
                );
            then.status(200).json_body(ok(json!({"view_id": "new-view"})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = ops::save(&ctx, parent, "Notes", "hi").await.unwrap();
    m.assert_async().await;
    assert_eq!(out["page"]["view_id"], "new-view");
    assert_eq!(out["block_count"], 1);
}

#[tokio::test]
async fn save_refuses_the_workspace_root() {
    let server = MockServer::start_async().await;
    let ctx = ctx_for(&server).await;
    assert!(ops::save(&ctx, "/", "T", "hi").await.is_err());
    assert!(ops::save(&ctx, WS, "T", "hi").await.is_err());
}

#[test]
fn server_order_reverses_only_tables() {
    let blocks = appf_core::markdown::parse_content_to_blocks(
        "| A | B |\n|---|---|\n| 1 | 2 |\n\n- x\n  - y\n  - z\n",
        "markdown",
    )
    .unwrap();
    let text = |v: &Value| v["data"]["delta"][0]["insert"].as_str().unwrap_or("").to_string();
    let table = ops::server_order(serde_json::to_value(&blocks[0]).unwrap());
    let rows = table["children"].as_array().unwrap();
    // Last row first, and in each row the last cell first.
    let first_row_cells: Vec<String> = rows[0]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cell| text(&cell["children"][0]))
        .collect();
    assert_eq!(first_row_cells, vec!["2", "1"]);
    let list = ops::server_order(serde_json::to_value(&blocks[1]).unwrap());
    let kids: Vec<String> = list["children"].as_array().unwrap().iter().map(text).collect();
    assert_eq!(kids, vec!["y", "z"]);
}
