use std::sync::{Arc, Mutex};

use appf_core::collab::decode_document;
use appf_core::{AppFlowyClient, Ctx};
use appf_doc::edit::{remove_blocks, top_level_blocks};
use appf_doc::ops::{self, Source};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

const WS: &str = "11111111-1111-1111-1111-111111111111";
const DOC: &str = "22222222-2222-2222-2222-222222222222";
const SPACE: &str = "66666666-6666-6666-6666-666666666666";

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

fn cyclic_doc() -> Doc {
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
    for (id, kids, text, parent, listed) in [
        ("p1", "k1", "First", "page", vec!["p1", "p2"]),
        ("p2", "k2", "Second", "p1", vec!["p1", "page", "p3"]),
        ("p3", "k3", "Third", "p2", vec!["p2"]),
        ("p4", "k4", "Last", "page", vec![]),
    ] {
        let ext = format!("t{id}");
        blocks.insert(&mut txn, id, block(id, "paragraph", parent, kids, Some(&ext)));
        tm.insert(&mut txn, ext.as_str(), TextPrelim::new(text));
        let list: Vec<In> = listed.into_iter().map(In::from).collect();
        cm.insert(&mut txn, kids, ArrayPrelim::from(list));
    }
    cm.insert(&mut txn, "page", ArrayPrelim::from(vec![In::from("p1"), In::from("p4")]));
    drop(txn);
    doc
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

fn decoded(doc: &Doc) -> appf_core::collab::Document {
    decode_document(&full_state(doc)).expect("decode")
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

async fn ctx_for(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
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

async fn mock_upload_answer(server: &MockServer, file_id: &str) {
    let file_id = file_id.to_string();
    server
        .mock_async(move |when, then| {
            when.method(PUT).path(format!("/api/file_storage/{WS}/v1/blob/{DOC}"));
            then.status(200).json_body(ok(json!({"file_id": file_id})));
        })
        .await;
}

async fn mock_folder_with_view_id(server: &MockServer, view_id: &str) {
    let view_id = view_id.to_string();
    server
        .mock_async(move |when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(json!({
                "view_id": WS, "name": "Workspace", "children": [{
                    "view_id": SPACE, "name": "General", "children": [
                        {"view_id": view_id, "name": "Notes", "layout": 0, "children": []},
                    ],
                }],
            })));
        })
        .await;
}

#[test]
fn rm_block_on_a_block_cycle_ends_and_removes_each_block_once() {
    let doc = cyclic_doc();
    let removed = remove_blocks(&doc, &["p1".to_string()]).expect("remove");
    assert_eq!(removed, vec!["p1", "p2", "p3"]);
    let after = decoded(&doc);
    for gone in ["p1", "p2", "p3"] {
        assert!(!after.blocks.contains_key(gone), "{gone} still in blocks");
    }
    for gone in ["k1", "k2", "k3"] {
        assert!(!after.children_map.contains_key(gone), "{gone} still in children_map");
    }
    for gone in ["tp1", "tp2", "tp3"] {
        assert!(!after.text_map.contains_key(gone), "{gone} still in text_map");
    }
}

#[test]
fn rm_block_never_removes_the_page_block_through_a_cycle() {
    let doc = cyclic_doc();
    remove_blocks(&doc, &["p2".to_string()]).expect("remove");
    let after = decoded(&doc);
    assert!(after.blocks.contains_key("page"));
    assert!(after.blocks.contains_key("p4"));
    assert!(after.children_map.contains_key("page"));
    let rows = top_level_blocks(&after);
    assert_eq!(rows.last().map(|row| row.id.as_str()), Some("p4"));
    assert!(remove_blocks(&doc, &["page".to_string()]).is_err());
}

#[test]
fn rm_block_given_ids_that_reach_each_other_removes_each_once() {
    let doc = cyclic_doc();
    let ids = ["p3".to_string(), "p1".to_string(), "p3".to_string(), "p2".to_string()];
    let mut removed = remove_blocks(&doc, &ids).expect("remove");
    removed.sort();
    assert_eq!(removed, vec!["p1", "p2", "p3"]);
}

#[test]
fn rm_block_on_a_block_that_lists_itself_ends() {
    let doc = cyclic_doc();
    {
        let data = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let Some(yrs::Out::YMap(document)) = data.get(&txn, "document") else {
            panic!("no document map");
        };
        let Some(yrs::Out::YMap(meta)) = document.get(&txn, "meta") else {
            panic!("no meta map");
        };
        let Some(yrs::Out::YMap(cm)) = meta.get(&txn, "children_map") else {
            panic!("no children_map");
        };
        cm.insert(&mut txn, "k4", ArrayPrelim::from(vec![In::from("p4"), In::from("p4")]));
    }
    let removed = remove_blocks(&doc, &["p4".to_string()]).expect("remove");
    assert_eq!(removed, vec!["p4"]);
}

#[tokio::test]
async fn rm_block_on_a_cyclic_document_from_the_server_ends_and_pushes_one_update() {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &cyclic_doc()).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let out = ops::remove(&ctx, DOC, &["p1".to_string()]).await.expect("remove");
    assert_eq!(out["removed"], json!(["p1", "p2", "p3"]));
    assert_eq!(bodies.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn doc_get_and_doc_blocks_on_a_cyclic_document_from_the_server_end() {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &cyclic_doc()).await;
    let ctx = ctx_for(&server).await;
    let markdown = ops::get_markdown(&ctx, DOC).await.expect("markdown");
    assert_eq!(markdown["markdown"], "First\n\nSecond\n\nThird\n\nLast\n");
    let blocks = ops::blocks(&ctx, DOC).await.expect("blocks");
    assert_eq!(blocks["blocks"].as_array().map(Vec::len), Some(2));
}

#[tokio::test]
async fn file_id_from_the_server_that_would_leave_its_url_segment_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tiny.mp4");
    std::fs::write(&file, b"0123456789").unwrap();
    for hostile in [
        "../../../gotrue/admin",
        "a/b",
        "a\\b",
        "a?x=1",
        "a#frag",
        "%2e%2e%2fadmin",
        "..",
        ".",
        "a\nb",
        "a\u{1b}[2J",
        "a\u{9b}b",
    ] {
        let server = MockServer::start_async().await;
        mock_upload_answer(&server, hostile).await;
        let ctx = ctx_for(&server).await;
        let err = ops::upload(&ctx, WS, DOC, &file).await.expect_err("refused");
        let text = err.to_string();
        assert!(text.contains("file_id that cannot go into a URL"), "{hostile:?}: {text}");
        assert!(!text.chars().any(char::is_control), "{hostile:?}: {text:?}");
    }
}

#[tokio::test]
async fn hostile_file_id_adds_no_block_to_the_document() {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &cyclic_doc()).await;
    let bodies = mock_web_update(&server).await;
    mock_upload_answer(&server, "../../../gotrue/admin").await;
    let ctx = ctx_for(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tiny.mp4");
    std::fs::write(&file, b"0123456789").unwrap();
    let result = ops::insert_media(&ctx, DOC, "video", Source::File(&file), None, None).await;
    assert!(result.is_err());
    assert!(bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ordinary_file_id_goes_into_the_url_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tiny.mp4");
    std::fs::write(&file, b"0123456789").unwrap();
    for file_id in ["Ab-_c.9.mp4", "abc.txt", "Ab-_c=.mp4", "9f8e7d6c"] {
        let server = MockServer::start_async().await;
        mock_upload_answer(&server, file_id).await;
        let ctx = ctx_for(&server).await;
        let (url, size) = ops::upload(&ctx, WS, DOC, &file).await.expect("upload");
        let want = format!("{}/api/file_storage/{WS}/v1/blob/{DOC}/{file_id}", server.base_url());
        assert_eq!(url, want);
        assert_eq!(size, 10);
    }
}

#[tokio::test]
async fn view_id_from_the_server_that_would_leave_its_path_segment_is_refused_for_a_document() {
    for hostile in ["../../admin", "a/b", "a?x=1", "a#frag", "%2e%2e", ".."] {
        let server = MockServer::start_async().await;
        mock_folder_with_view_id(&server, hostile).await;
        let elsewhere = server
            .mock_async(|when, then| {
                when.path_includes("/collab/");
                then.status(200).json_body(ok(json!({"doc_state": full_state(&cyclic_doc())})));
            })
            .await;
        let ctx = ctx_for(&server).await;
        for result in [
            ops::get_markdown(&ctx, "General/Notes").await,
            ops::blocks(&ctx, "General/Notes").await,
            ops::get_json(&ctx, "General/Notes").await,
            ops::remove(&ctx, "General/Notes", &["p1".to_string()]).await,
        ] {
            let text = result.expect_err("refused").to_string();
            assert!(text.contains("cannot go into a request path"), "{hostile:?}: {text}");
        }
        elsewhere.assert_calls_async(0).await;
    }
}

#[tokio::test]
async fn ordinary_view_id_from_the_server_still_resolves_a_document() {
    let server = MockServer::start_async().await;
    mock_folder_with_view_id(&server, DOC).await;
    mock_collab_get(&server, &cyclic_doc()).await;
    let ctx = ctx_for(&server).await;
    let markdown = ops::get_markdown(&ctx, "General/Notes").await.expect("markdown");
    assert_eq!(markdown["view_id"], DOC);
    assert_eq!(markdown["name"], "Notes");
}
