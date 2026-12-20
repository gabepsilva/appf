use std::path::Path;
use std::sync::{Arc, Mutex};

use appf_doc::edit::{dangling_ids, insert_media_block, remove_blocks, top_level_blocks};
use appf_doc::ops::{self, Source};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, Transact};

mod common;
use common::*;

fn block(id: &str, ty: &str, parent: &str, children: &str, ext: Option<&str>) -> MapPrelim {
    MapPrelim::from_iter(vec![
        ("id", In::from(id)),
        ("ty", In::from(ty)),
        ("parent", In::from(parent)),
        ("children", In::from(children)),
        ("data", In::from("{}")),
        ("external_id", ext.map_or(In::Any(Any::Null), In::from)),
        (
            "external_type",
            ext.map_or(In::Any(Any::Null), |_| In::from("text")),
        ),
    ])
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
    blocks.insert(&mut txn, "page", block("page", "page", "", "page", None));
    for (id, kids, text, parent) in [
        ("p1", "k1", "First", "page"),
        ("p2", "k2", "Second", "page"),
        ("p3", "k3", "Inside", "p2"),
        ("p4", "k4", "Last", "page"),
    ] {
        let ext = format!("t{id}");
        blocks.insert(
            &mut txn,
            id,
            block(id, "paragraph", parent, kids, Some(&ext)),
        );
        tm.insert(&mut txn, ext.as_str(), TextPrelim::new(text));
        let list: Vec<In> = if id == "p2" {
            vec![In::from("p3")]
        } else {
            vec![]
        };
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

fn root_ids(doc: &Doc) -> Vec<String> {
    top_level_blocks(&decoded(doc))
        .into_iter()
        .map(|r| r.id)
        .collect()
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
    assert_eq!(removed, vec!["p2", "p3", "p1"]);
    let d = decoded(&doc);
    assert_eq!(root_ids(&doc), vec!["p4"]);
    assert!(dangling_ids(&d).is_empty(), "{:?}", dangling_ids(&d));
    for gone in ["p1", "p2", "p3"] {
        assert!(!d.blocks.contains_key(gone), "{gone} still in blocks");
    }
    for gone in ["k1", "k2", "k3"] {
        assert!(
            !d.children_map.contains_key(gone),
            "{gone} still in children_map"
        );
    }
    for gone in ["tp1", "tp2", "tp3"] {
        assert!(!d.text_map.contains_key(gone), "{gone} still in text_map");
    }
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
        ops::MediaOptions::default(),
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

    let out = ops::insert_media(
        &ctx,
        DOC,
        "video",
        Source::File(&file),
        ops::MediaOptions {
            name: Some("Clip"),
            index: Some(1),
            ..Default::default()
        },
    )
    .await
    .expect("video upload");
    put.assert_async().await;
    let block_id = out["block_id"].as_str().unwrap().to_string();

    let bodies = bodies.lock().unwrap().clone();
    let after = apply_pushed(&original, &bodies[0]);
    assert_eq!(root_ids(&after), vec!["p1", &block_id, "p2", "p4"]);
    let data = &decoded(&after).blocks[&block_id].data;
    let want = format!(
        "{}/api/file_storage/{WS}/v1/blob/{DOC}/{file_id}",
        server.base_url()
    );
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
    let out = ops::insert_media(
        &ctx,
        DOC,
        "image",
        Source::Url("https://example.com/a.png"),
        ops::MediaOptions {
            index: Some(0),
            ..Default::default()
        },
    )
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
    let err = ops::insert_media(
        &ctx,
        DOC,
        "video",
        Source::File(Path::new("/no/such.mp4")),
        ops::MediaOptions::default(),
    )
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
    assert_eq!(
        blocks["blocks"][1],
        json!({
            "index": 1, "id": "p2", "type": "paragraph", "preview": "Second",
            "text": [{"insert": "Second"}],
        })
    );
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
            then.status(200)
                .json_body(ok(json!({"collab": {"document": {"page_id": "x"}}})));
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
    let out = ops::append(
        &ctx,
        DOC,
        "# Title\n\nHello **there**\n\n- a\n  - b\n  - c\n",
    )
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
    let kids: Vec<&str> = bodies[2]["blocks"][0]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["data"]["delta"][0]["insert"].as_str().unwrap())
        .collect();
    assert_eq!(kids, vec!["b", "c"]);
}

async fn appended_texts(content: &str, smart_symbols: bool) -> Vec<Value> {
    let server = MockServer::start_async().await;
    let path = format!("/api/workspace/{WS}/page-view/{DOC}/append-block");
    let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let keep = bodies.clone();
    server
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
    let options = ops::AppendOptions {
        smart_symbols,
        ..Default::default()
    };
    ops::append_with(&ctx, DOC, content, options).await.unwrap();
    let bodies = bodies.lock().unwrap().clone();
    bodies
        .iter()
        .map(|b| b["blocks"][0]["data"]["delta"].clone())
        .collect()
}

#[tokio::test]
async fn append_with_smart_symbols_types_arrows_and_dashes_but_not_in_code() {
    let content = "a -> b => c -- d `x -> y`\n\n```\ne -> f\n```\n";
    assert_eq!(
        appended_texts(content, true).await,
        vec![
            json!([{"insert": "a → b ⇒ c — d "}, {"insert": "x -> y", "attributes": {"code": true}}]),
            json!([{"insert": "e -> f"}]),
        ]
    );
    assert_eq!(
        appended_texts(content, false).await[0][0]["insert"],
        "a -> b => c -- d "
    );
}

#[tokio::test]
async fn append_rejects_empty_content() {
    let server = MockServer::start_async().await;
    let ctx = ctx_for(&server).await;
    assert!(ops::append(&ctx, DOC, "  \n").await.is_err());
}

#[tokio::test]
async fn append_of_a_lone_no_break_space_line_adds_a_paragraph() {
    assert_eq!(
        appended_texts("\u{a0}\n", false).await,
        vec![json!([{"insert": "\u{a0}"}])]
    );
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
            then.status(200)
                .json_body(ok(json!({"view_id": "new-view"})));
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

fn first_text(block: &Value) -> String {
    block["data"]["delta"][0]["insert"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn outline(block: &Value) -> String {
    let inside: Vec<String> = block["children"]
        .as_array()
        .map(|children| children.iter().map(outline).collect())
        .unwrap_or_default();
    let name = match first_text(block) {
        text if text.is_empty() => block["type"].as_str().unwrap_or("").to_string(),
        text => text,
    };
    if inside.is_empty() {
        name
    } else {
        format!("{name}({})", inside.join(" "))
    }
}

fn holds_blocks(block: &Value) -> bool {
    block["children"]
        .as_array()
        .is_some_and(|children| !children.is_empty())
}

fn as_the_endpoint_stores(sent: &Value) -> Value {
    let mut stored = sent.clone();
    let Some(children) = sent["children"].as_array() else {
        return stored;
    };
    let mut kept: Vec<Value> = Vec::new();
    let mut last_place = None;
    for (at, child) in children.iter().enumerate() {
        let after_a_sibling = at > 0 && !holds_blocks(&children[at - 1]);
        let place = match (after_a_sibling, last_place) {
            (true, Some(place)) => place + 1,
            _ => 0,
        };
        kept.insert(place, as_the_endpoint_stores(child));
        last_place = Some(place);
    }
    stored["children"] = Value::Array(kept);
    stored
}

fn read(markdown: &str) -> Vec<Value> {
    appf_core::markdown::parse_content_to_blocks(markdown, "markdown")
        .unwrap()
        .iter()
        .map(|block| serde_json::to_value(block).unwrap())
        .collect()
}

fn of_kind(ty: &str, text: &str, children: Vec<Value>) -> Value {
    json!({"type": ty, "data": {"delta": [{"insert": text}]}, "children": children})
}

#[test]
fn the_endpoint_model_stores_what_the_server_was_seen_to_store() {
    let stored = |markdown: &str| outline(&as_the_endpoint_stores(&read(markdown)[0]));
    assert_eq!(
        stored("- a\n  - a1\n    - a1x\n  - a2\n  - a3\n"),
        "a(a2 a3 a1(a1x))"
    );
    assert_eq!(
        stored("- a\n  - a1\n  - a2\n    - a2x\n  - a3\n"),
        "a(a3 a1 a2(a2x))"
    );
    assert_eq!(
        stored("- a\n  - a1\n    - x\n  - a2\n    - y\n  - a3\n  - a4\n"),
        "a(a3 a4 a2(y) a1(x))"
    );
    assert_eq!(
        stored("- a\n  - a1\n  - a2\n  - a3\n    - a3x\n"),
        "a(a1 a2 a3(a3x))"
    );
}

#[test]
fn a_block_sent_in_server_order_is_stored_in_the_order_written() {
    for markdown in [
        "plain\n",
        "- a\n  - a1\n  - a2\n  - a3\n",
        "- a\n  - a1\n  - a2\n  - a3\n    - a3x\n",
        "- a\n  - a1\n    - x\n  - a2\n    - y\n",
        "1. a\n  1. a1\n  2. a2\n    1. deep\n    2. deeper\n      - [ ] last\n",
        "| A | B | C |\n|---|---|---|\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |\n",
        "| A |\n|---|\n| - [ ] call<br>- write<br>x |\n",
    ] {
        let written = &read(markdown)[0];
        let sent = ops::server_order(written).expect(markdown);
        assert_eq!(
            outline(&as_the_endpoint_stores(&sent)),
            outline(written),
            "{markdown}"
        );
    }
}

#[test]
fn server_order_sends_the_rows_and_cells_of_a_table_last_first_and_a_list_as_written() {
    let blocks = read("| A | B |\n|---|---|\n| 1 | 2 |\n\n- x\n  - y\n  - z\n");
    assert_eq!(
        outline(&ops::server_order(&blocks[0]).unwrap()),
        "simple_table(simple_table_row(simple_table_cell(2) simple_table_cell(1)) \
         simple_table_row(simple_table_cell(B) simple_table_cell(A)))"
    );
    assert_eq!(outline(&ops::server_order(&blocks[1]).unwrap()), "x(y z)");
}

#[test]
fn server_order_keeps_the_blocks_inside_a_table_cell_in_order() {
    let table = ops::server_order(&read("| A |\n|---|\n| - [ ] call<br>- write<br>x |\n")[0]);
    let cell = &table.unwrap()["children"][0]["children"][0];
    assert_eq!(outline(cell), "simple_table_cell(call write x)");
}

#[test]
fn no_order_sent_to_the_endpoint_keeps_a_block_after_a_sibling_that_holds_blocks() {
    for markdown in [
        "- a\n  - a1\n    - a1x\n  - a2\n  - a3\n",
        "- a\n  - a1\n  - a2\n    - a2x\n  - a3\n",
        "1. a\n  1. a1\n    1. a1x\n  2. a2\n",
        "- [ ] a\n  - [ ] a1\n    - [x] a1x\n  - [ ] a2\n",
        "- top\n  - a\n    - a1\n      - a1x\n    - a2\n",
        "- a\n  - a1\n    > quoted\n  plain under a\n",
    ] {
        assert_eq!(ops::server_order(&read(markdown)[0]), None, "{markdown}");
    }
    for ty in ["toggle_list", "quote", "callout", "bulleted_list"] {
        let leaf = |text: &str| of_kind("paragraph", text, vec![]);
        let first = of_kind(ty, "inner", vec![leaf("deep")]);
        let block = of_kind(ty, "outer", vec![first.clone(), leaf("after")]);
        assert_eq!(ops::server_order(&block), None, "{ty}");
        let last = of_kind(ty, "outer", vec![leaf("before"), first]);
        assert_eq!(ops::server_order(&last), Some(last.clone()), "{ty}");
    }
}

#[tokio::test]
async fn save_sends_a_table_and_a_nested_list_in_the_order_written() {
    let server = MockServer::start_async().await;
    let parent = "33333333-3333-3333-3333-333333333333";
    let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let keep = bodies.clone();
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/page-view"))
                .is_true(move |req| {
                    if let Ok(v) = serde_json::from_slice::<Value>(req.body().as_ref()) {
                        keep.lock().unwrap().push(v);
                    }
                    true
                });
            then.status(200)
                .json_body(ok(json!({"view_id": "new-view"})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let markdown = "| A | B | C |\n| --- | --- | --- |\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |\n\n\
                    - a\n  - a1\n    - a1x\n  - a2\n";
    ops::save(&ctx, parent, "Notes", markdown).await.unwrap();
    let bodies = bodies.lock().unwrap().clone();
    let sent: Vec<String> = bodies[0]["page_data"]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(outline)
        .collect();
    let cells = |texts: [&str; 3]| {
        let cells = texts.map(|text| format!("simple_table_cell({text})"));
        format!("simple_table_row({})", cells.join(" "))
    };
    assert_eq!(
        sent,
        vec![
            format!(
                "simple_table({} {} {})",
                cells(["A", "B", "C"]),
                cells(["1", "2", "3"]),
                cells(["4", "5", "6"])
            ),
            "a(a1(a1x) a2)".to_string(),
        ]
    );
}

#[tokio::test]
async fn save_tells_the_server_about_a_mentioned_member_of_the_new_page() {
    const ME: &str = "a1111111-1111-4111-8111-111111111111";
    const ADA: &str = "a2222222-2222-4222-8222-222222222222";
    let parent = "33333333-3333-3333-3333-333333333333";
    for answer in [200, 400] {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET)
                    .path(format!("/api/workspace/{WS}/mentionable-person"));
                then.status(200).json_body(ok(json!({"persons": [
                    {"person_id": ADA, "name": "Ada Example", "email": "ada@example.com"}
                ]})));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/api/user/profile");
                then.status(200).json_body(ok(json!({"uuid": ME})));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path(format!("/api/workspace/{WS}/folder"));
                then.status(200)
                    .json_body(ok(json!({"view_id": WS, "name": "", "children": []})));
            })
            .await;
        let created = Arc::new(Mutex::new(Vec::<Value>::new()));
        let keep = created.clone();
        server
            .mock_async(move |when, then| {
                when.method(POST)
                    .path(format!("/api/workspace/{WS}/page-view"))
                    .is_true(move |req| {
                        if let Ok(v) = serde_json::from_slice::<Value>(req.body().as_ref()) {
                            keep.lock().unwrap().push(v);
                        }
                        true
                    });
                then.status(200)
                    .json_body(ok(json!({"view_id": "new-view"})));
            })
            .await;
        let told = server
            .mock_async(|when, then| {
                when.method(PUT)
                    .path_includes("/page-mention")
                    .json_body_includes(json!({"person_id": ADA}).to_string());
                then.status(answer)
                    .json_body(json!({"code": i32::from(answer == 400), "message": "refused"}));
            })
            .await;
        let ctx = ctx_for(&server).await;
        let out = ops::save(&ctx, parent, "Notes", "Ask @[Ada](person:ada@example.com)")
            .await
            .expect("saved");
        told.assert_async().await;
        let body = created.lock().unwrap()[0].clone();
        let view_id = body["view_id"].as_str().expect("a view id of the new page");
        assert_eq!(body["collab_id"], view_id);
        assert_eq!(
            body["page_data"]["children"][0]["data"]["delta"][1]["attributes"]["mention"]
                ["page_id"],
            view_id
        );
        assert_eq!(out.get("warning").is_some(), answer == 400, "{out}");
    }
}
