use std::sync::{Arc, Mutex};

use appf_core::collab::{decode_document, Document};
use appf_core::delta::DeltaOp;
use appf_core::{AppFlowyClient, Ctx};
use appf_doc::edit::dangling_ids;
use appf_doc::ops::{self, Source};
use appf_doc::slash::{self, AddArgs, Kind};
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

struct Start<'a> {
    id: &'a str,
    ty: &'a str,
    data: &'a str,
    text: &'a str,
    children: &'a [&'a str],
}

fn blank() -> Start<'static> {
    Start { id: "first", ty: "paragraph", data: "{}", text: "", children: &[] }
}

fn doc_with(top: &[Start<'_>]) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let cm = meta.insert(&mut txn, "children_map", empty_map());
    let tm = meta.insert(&mut txn, "text_map", empty_map());
    let block = |id: &str, ty: &str, parent: &str, data: &str, text: bool| {
        MapPrelim::from_iter(vec![
            ("id", In::from(id)),
            ("ty", In::from(ty)),
            ("parent", In::from(parent)),
            ("children", In::from(id)),
            ("data", In::from(data)),
            ("external_id", if text { In::from(id) } else { In::Any(Any::Null) }),
            ("external_type", if text { In::from("text") } else { In::Any(Any::Null) }),
        ])
    };
    blocks.insert(&mut txn, "page", block("page", "page", "", "{}", false));
    for start in top {
        blocks.insert(&mut txn, start.id, block(start.id, start.ty, "page", start.data, true));
        tm.insert(&mut txn, start.id, TextPrelim::new(start.text));
        for kid in start.children {
            blocks.insert(&mut txn, *kid, block(kid, "paragraph", start.id, "{}", true));
            tm.insert(&mut txn, *kid, TextPrelim::new("inside"));
            cm.insert(&mut txn, *kid, ArrayPrelim::from(Vec::<In>::new()));
        }
        let kids: Vec<In> = start.children.iter().map(|kid| In::from(*kid)).collect();
        cm.insert(&mut txn, start.id, ArrayPrelim::from(kids));
    }
    let ids: Vec<In> = top.iter().map(|start| In::from(start.id)).collect();
    cm.insert(&mut txn, "page", ArrayPrelim::from(ids));
    drop(txn);
    doc
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

fn decoded(doc: &Doc) -> Document {
    decode_document(&full_state(doc)).expect("decode")
}

#[test]
fn only_a_lone_empty_first_paragraph_counts_as_a_blank_start() {
    assert_eq!(slash::blank_start(&doc_with(&[blank()])).unwrap().as_deref(), Some("first"));
    assert_eq!(slash::blank_start(&doc_with(&[])).unwrap(), None);
    let kept = [
        vec![Start { text: "words", ..blank() }],
        vec![Start { ty: "heading", data: "{\"level\":1}", ..blank() }],
        vec![Start { data: "{\"delta\":[{\"insert\":\"old form\"}]}", ..blank() }],
        vec![Start { children: &["kid"], ..blank() }],
        vec![blank(), Start { id: "second", ..blank() }],
    ];
    for (n, top) in kept.iter().enumerate() {
        assert_eq!(slash::blank_start(&doc_with(top)).unwrap(), None, "case {n}");
    }
    let old_empty = [Start { data: "{\"delta\":[]}", ..blank() }];
    assert_eq!(slash::blank_start(&doc_with(&old_empty)).unwrap().as_deref(), Some("first"));
}

#[test]
fn the_new_block_takes_the_place_of_the_blank_start() {
    let doc = doc_with(&[blank()]);
    let found = slash::blank_start(&doc).unwrap();
    let spec = slash::text_spec(Kind::Heading1, "Title", false, None).unwrap();
    let (id, at) = slash::insert_tree(&doc, &spec, None).unwrap();
    assert_eq!(at, 1);
    assert_eq!(slash::drop_blank_start(&doc, found.as_deref(), at).unwrap(), 0);
    let d = decoded(&doc);
    assert_eq!(d.children_map["page"], vec![id.clone()]);
    assert!(!d.blocks.contains_key("first"));
    assert!(!d.children_map.contains_key("first"));
    assert!(!d.text_map.contains_key("first"));
    assert_eq!(d.text_map[&id], vec![DeltaOp::plain("Title")]);
    assert!(dangling_ids(&d).is_empty());
    assert_eq!(slash::drop_blank_start(&doc, None, 3).unwrap(), 3);
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

async fn ctx_for(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

async fn mock_doc(server: &MockServer, original: &Doc) -> Arc<Mutex<Vec<Value>>> {
    let bytes = full_state(original);
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}"))
                .query_param("collab_type", "0");
            then.status(200).json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
    let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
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

fn after_push(original: &Doc, bodies: &Arc<Mutex<Vec<Value>>>) -> Document {
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1, "one web-update");
    let pushed: Vec<u8> = bodies[0]["doc_state"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_u64().unwrap() as u8)
        .collect();
    let after = Doc::new();
    let mut txn = after.transact_mut();
    txn.apply_update(Update::decode_v1(&full_state(original)).unwrap()).unwrap();
    txn.apply_update(Update::decode_v1(&pushed).unwrap()).unwrap();
    drop(txn);
    decoded(&after)
}

#[tokio::test]
async fn doc_add_on_a_new_page_leaves_no_empty_paragraph_above_the_block() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[blank()]);
    let bodies = mock_doc(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.text = Some("| a | b |\n|---|---|\n| 1 | 2 |".into());
    let out = slash::add(&ctx, &a).await.expect("doc add");
    assert_eq!(out["index"], 0);
    assert_eq!(out["replaced_empty_paragraph"], "first");
    let d = after_push(&original, &bodies);
    assert_eq!(d.children_map["page"], vec![out["block_id"].as_str().unwrap().to_string()]);
    assert!(!d.blocks.contains_key("first"));
    assert!(!d.text_map.contains_key("first"));
    assert!(dangling_ids(&d).is_empty());
}

#[tokio::test]
async fn doc_add_keeps_a_first_paragraph_that_has_text() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[Start { text: "Keep me", ..blank() }]);
    let bodies = mock_doc(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new(DOC, Kind::Text);
    a.text = Some("Second".into());
    let out = slash::add(&ctx, &a).await.expect("doc add");
    assert_eq!(out["index"], 1);
    assert_eq!(out.get("replaced_empty_paragraph"), None);
    let d = after_push(&original, &bodies);
    assert_eq!(d.children_map["page"], vec!["first".to_string(), out["block_id"].as_str().unwrap().to_string()]);
    assert_eq!(d.text_map["first"], vec![DeltaOp::plain("Keep me")]);
}

#[tokio::test]
async fn an_image_on_a_new_page_also_takes_the_place_of_the_empty_paragraph() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[blank()]);
    let bodies = mock_doc(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let out = ops::insert_media(&ctx, DOC, "image", Source::Url("https://example.com/a.png"), None, None)
        .await
        .expect("doc image");
    assert_eq!(out["index"], 0);
    assert_eq!(out["replaced_empty_paragraph"], "first");
    let id = out["block_id"].as_str().unwrap().to_string();
    let d = after_push(&original, &bodies);
    assert_eq!(d.children_map["page"], vec![id.clone()]);
    assert_eq!(
        d.blocks[&id].data,
        json!({"url": "https://example.com/a.png", "caption": "", "align": "center", "image_type": 2})
    );
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
    bytes
}

#[test]
fn image_size_reads_the_pixel_size_of_png_gif_jpeg_and_webp() {
    assert_eq!(ops::image_size(&png(320, 200)), Some((320, 200)));
    let gif = b"GIF89a\x40\x01\xc8\x00\x80\x00\x00";
    assert_eq!(ops::image_size(gif), Some((320, 200)));
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46];
    jpeg.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x03, 0x00]);
    jpeg.extend_from_slice(&[0xFF, 0xC2, 0x00, 0x0B, 0x08, 0x00, 0xC8, 0x01, 0x40, 0x03]);
    assert_eq!(ops::image_size(&jpeg), Some((320, 200)));
    let mut lossy = b"RIFF\x00\x00\x00\x00WEBPVP8 \x00\x00\x00\x00".to_vec();
    lossy.extend_from_slice(&[0x00, 0x00, 0x00, 0x9D, 0x01, 0x2A, 0x40, 0x01, 0xC8, 0x00]);
    assert_eq!(ops::image_size(&lossy), Some((320, 200)));
    let mut extended = b"RIFF\x00\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00\x00\x00\x00\x00".to_vec();
    extended.extend_from_slice(&[0x3F, 0x01, 0x00, 0xC7, 0x00, 0x00]);
    assert_eq!(ops::image_size(&extended), Some((320, 200)));
    let mut lossless = b"RIFF\x00\x00\x00\x00WEBPVP8L\x00\x00\x00\x00\x2f".to_vec();
    lossless.extend_from_slice(&((319u32) | (199u32 << 14)).to_le_bytes());
    assert_eq!(ops::image_size(&lossless), Some((320, 200)));
}

#[test]
fn image_size_gives_nothing_for_other_or_cut_off_files() {
    assert_eq!(ops::image_size(b""), None);
    assert_eq!(ops::image_size(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), None);
    assert_eq!(ops::image_size(&png(320, 200)[..18]), None);
    assert_eq!(ops::image_size(&png(0, 200)), None);
    assert_eq!(ops::image_size(&[0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xFF]), None);
    assert_eq!(ops::image_size(&[0xFF, 0xD8, 0xFF, 0xD9]), None);
    assert_eq!(ops::image_size(b"RIFF\x00\x00\x00\x00WEBPVP8 "), None);
}

#[tokio::test]
async fn an_uploaded_image_keeps_its_own_width_and_sits_in_the_middle() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[Start { text: "Above", ..blank() }]);
    let bodies = mock_doc(&server, &original).await;
    let put = server
        .mock_async(|when, then| {
            when.method(PUT).path(format!("/api/file_storage/{WS}/v1/blob/{DOC}"));
            then.status(200).json_body(ok(json!({"file_id": "abc.png"})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("small.png");
    std::fs::write(&file, png(320, 200)).unwrap();
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new(DOC, Kind::Image);
    a.file = vec![file];
    let out = slash::add(&ctx, &a).await.expect("doc add image");
    put.assert_async().await;
    let id = out["block_id"].as_str().unwrap().to_string();
    let d = after_push(&original, &bodies);
    let stored = format!("{}/api/file_storage/{WS}/v1/blob/{DOC}/abc.png", server.base_url());
    assert_eq!(
        d.blocks[&id].data,
        json!({"url": stored, "caption": "", "align": "center", "image_type": 1, "width": 320})
    );
    assert_eq!(d.children_map["page"], vec!["first".to_string(), id]);
}

#[tokio::test]
async fn an_uploaded_file_of_unknown_size_gets_no_width() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[Start { text: "Above", ..blank() }]);
    let bodies = mock_doc(&server, &original).await;
    server
        .mock_async(|when, then| {
            when.method(PUT).path(format!("/api/file_storage/{WS}/v1/blob/{DOC}"));
            then.status(200).json_body(ok(json!({"file_id": "abc.svg"})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("drawing.svg");
    std::fs::write(&file, b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
    let ctx = ctx_for(&server).await;
    let out = ops::insert_media(&ctx, DOC, "image", Source::File(&file), None, None)
        .await
        .expect("doc image");
    let d = after_push(&original, &bodies);
    let data = &d.blocks[out["block_id"].as_str().unwrap()].data;
    assert_eq!(data.get("width"), None);
    assert_eq!(data["align"], "center");
    assert_eq!(data["image_type"], 1);
}
