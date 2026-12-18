use std::collections::HashMap;

use appf_core::markdown::parse_markdown_to_blocks;
use appf_doc::note::{note_blocks, note_markdown, note_title, run_note};
use appf_doc::Cmd;
use clap::Parser;
use httpmock::prelude::*;
use serde_json::{json, Value};

mod common;
use common::*;

const NOTE: &str = "33333333-3333-4333-8333-333333333333";

#[derive(Parser)]
struct Line {
    #[command(subcommand)]
    cmd: Cmd,
}

fn note_cmd(args: &[&str]) -> appf_doc::note::NoteCmd {
    let mut line = vec!["appf", "note"];
    line.extend_from_slice(args);
    match Line::parse_from(line).cmd {
        Cmd::Note(cmd) => cmd,
        _ => unreachable!("a note command"),
    }
}

fn shopping_note() -> Value {
    json!({"id": NOTE, "data": [
        {"type": "paragraph", "delta": [{"insert": "Shopping list", "attributes": {}}], "children": []},
        {"type": "bulleted_list", "delta": [{"insert": "milk", "attributes": {}}], "children": []},
        {"type": "todo_list", "data": {"checked": false}, "delta": [
            {"insert": "call ", "attributes": {}}, {"insert": "mom", "attributes": {"bold": true}}
        ], "children": []}
    ]})
}

#[test]
fn markdown_becomes_the_blocks_the_note_editor_of_the_web_app_writes() {
    let blocks = parse_markdown_to_blocks(
        "Shopping list\n\n- milk\n  - oat\n- [ ] call **mom**\n",
        None,
    )
    .into_iter()
    .map(|block| serde_json::to_value(block).unwrap())
    .collect();
    let blocks = note_blocks(blocks);
    assert_eq!(
        blocks,
        json!([
            {"type": "paragraph", "delta": [{"insert": "Shopping list"}], "children": []},
            {"type": "bulleted_list", "delta": [{"insert": "milk"}], "children": [
                {"type": "bulleted_list", "delta": [{"insert": "oat"}], "children": []}
            ]},
            {"type": "todo_list", "data": {"checked": false}, "delta": [
                {"insert": "call "}, {"insert": "mom", "attributes": {"bold": true}}
            ], "children": []}
        ])
        .as_array()
        .unwrap()
        .clone()
    );
}

#[test]
fn a_note_of_the_web_app_reads_as_markdown_with_its_first_line_as_title() {
    let note = shopping_note();
    assert_eq!(
        note_markdown(&note, &HashMap::new()),
        "Shopping list\n\n- milk\n\n- [ ] call **mom**\n"
    );
    assert_eq!(note_title(&note), "Shopping list");
    let empty = json!({"data": [{"type": "paragraph", "delta": [{"insert": ""}], "children": []}]});
    assert_eq!(note_title(&empty), "Untitled");
}

#[tokio::test]
async fn every_note_is_listed_also_past_the_first_hundred() {
    let server = MockServer::start_async().await;
    let first = server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/quick-note"))
            .query_param("offset", "0")
            .query_param("limit", "100");
        let notes: Vec<Value> = (0..100).map(|_| shopping_note()).collect();
        then.status(200)
            .json_body(ok(json!({"quick_notes": notes, "has_more": true})));
    });
    let second = server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/quick-note"))
            .query_param("offset", "100");
        then.status(200).json_body(ok(
            json!({"quick_notes": [shopping_note()], "has_more": false}),
        ));
    });
    let ctx = ctx_for(&server).await;
    let notes = appf_doc::note::all_notes(&ctx, WS).await.unwrap();
    assert_eq!(notes.len(), 101);
    first.assert();
    second.assert();
}

#[tokio::test]
async fn a_new_note_is_made_empty_and_then_given_its_text_as_the_web_app_does() {
    let server = MockServer::start_async().await;
    let posted = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/quick-note"))
            .json_body(json!({"data": [
                {"type": "paragraph", "delta": [{"insert": ""}], "children": []}
            ]}));
        then.status(200)
            .json_body(ok(json!({"id": NOTE, "data": []})));
    });
    let put = server.mock(|when, then| {
        when.method(PUT)
            .path(format!("/api/workspace/{WS}/quick-note/{NOTE}"))
            .json_body(json!({"data": [
                {"type": "heading", "data": {"level": 1}, "delta": [{"insert": "Plan"}], "children": []}
            ]}));
        then.status(200).json_body(ok(Value::Null));
    });
    let read_back = server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/quick-note"));
        then.status(200).json_body(ok(
            json!({"quick_notes": [shopping_note()], "has_more": false}),
        ));
    });
    let ctx = ctx_for(&server).await;
    run_note(&ctx, note_cmd(&["add", "--content", "# Plan"]))
        .await
        .unwrap();
    posted.assert();
    put.assert();
    read_back.assert();
}

#[tokio::test]
async fn a_new_note_whose_text_the_server_refuses_is_not_left_empty() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/quick-note"));
        then.status(200)
            .json_body(ok(json!({"id": NOTE, "data": []})));
    });
    server.mock(|when, then| {
        when.method(PUT)
            .path(format!("/api/workspace/{WS}/quick-note/{NOTE}"));
        then.status(500).body("no");
    });
    let deleted = server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("/api/workspace/{WS}/quick-note/{NOTE}"));
        then.status(200).json_body(ok(Value::Null));
    });
    let ctx = ctx_for(&server).await;
    run_note(&ctx, note_cmd(&["add", "--content", "eggs"]))
        .await
        .unwrap_err();
    deleted.assert();
}

#[tokio::test]
async fn a_note_is_changed_and_deleted_by_its_id_and_a_delete_needs_a_yes() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/quick-note"));
        then.status(200).json_body(ok(
            json!({"quick_notes": [shopping_note()], "has_more": false}),
        ));
    });
    let put = server.mock(|when, then| {
        when.method(PUT)
            .path(format!("/api/workspace/{WS}/quick-note/{NOTE}"))
            .json_body(json!({"data": [
                {"type": "paragraph", "delta": [{"insert": "eggs"}], "children": []}
            ]}));
        then.status(200).json_body(ok(Value::Null));
    });
    let deleted = server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("/api/workspace/{WS}/quick-note/{NOTE}"));
        then.status(200).json_body(ok(Value::Null));
    });
    let ctx = ctx_for(&server).await;
    run_note(&ctx, note_cmd(&["set", NOTE, "--content", "eggs"]))
        .await
        .unwrap();
    put.assert();
    let refused = run_note(&ctx, note_cmd(&["rm", NOTE])).await.unwrap_err();
    assert!(refused.to_string().contains("--yes"), "{refused}");
    deleted.assert_calls(0);
    run_note(&ctx, note_cmd(&["rm", NOTE, "--yes"]))
        .await
        .unwrap();
    deleted.assert();
    let missing = run_note(
        &ctx,
        note_cmd(&["get", "44444444-4444-4444-8444-444444444444"]),
    )
    .await
    .unwrap_err();
    assert!(missing.to_string().contains("no quick note"), "{missing}");
}

#[tokio::test]
async fn a_search_sends_the_text_as_the_quick_notes_panel_does() {
    let server = MockServer::start_async().await;
    let searched = server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/quick-note"))
            .query_param("offset", "0")
            .query_param("limit", "100")
            .query_param("search_term", "milk run");
        then.status(200).json_body(ok(
            json!({"quick_notes": [shopping_note()], "has_more": false}),
        ));
    });
    let ctx = ctx_for(&server).await;
    let found = appf_doc::note::notes_holding(&ctx, WS, Some("milk run"))
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    searched.assert();
    let empty = run_note(&ctx, note_cmd(&["search", " "]))
        .await
        .unwrap_err();
    assert!(empty.to_string().contains("note list"), "{empty}");
}

#[tokio::test]
async fn a_server_without_its_search_service_is_named_as_the_cause() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/quick-note"))
            .query_param_exists("search_term");
        then.status(200).json_body(json!({
            "code": 1054,
            "message": "Search is temporarily unavailable. Please try again later."
        }));
    });
    let ctx = ctx_for(&server).await;
    let refused = run_note(&ctx, note_cmd(&["search", "milk"]))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("search service"), "{refused}");
}

fn saved_note_mocks(server: &MockServer) {
    server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/quick-note"));
        then.status(200)
            .json_body(ok(json!({"id": NOTE, "data": []})));
    });
    server.mock(|when, then| {
        when.method(PUT)
            .path(format!("/api/workspace/{WS}/quick-note/{NOTE}"));
        then.status(200).json_body(ok(Value::Null));
    });
}

#[tokio::test]
async fn a_saved_note_is_not_an_error_when_reading_it_back_fails() {
    let server = MockServer::start_async().await;
    saved_note_mocks(&server);
    let read_back = server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/quick-note"));
        then.status(404)
            .json_body(json!({"code": 1, "message": "gone"}));
    });
    let ctx = ctx_for(&server).await;
    run_note(&ctx, note_cmd(&["add", "--content", "eggs"]))
        .await
        .unwrap();
    assert!(read_back.calls() >= 1);
}

#[tokio::test]
async fn a_saved_note_is_not_an_error_when_the_list_does_not_hold_it_yet() {
    let server = MockServer::start_async().await;
    saved_note_mocks(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/quick-note"));
        then.status(200)
            .json_body(ok(json!({"quick_notes": [], "has_more": false})));
    });
    let ctx = ctx_for(&server).await;
    run_note(&ctx, note_cmd(&["add", "--content", "eggs"]))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_new_note_that_cannot_be_filled_or_deleted_is_named_as_left_empty() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/quick-note"));
        then.status(200)
            .json_body(ok(json!({"id": NOTE, "data": []})));
    });
    server.mock(|when, then| {
        when.method(PUT)
            .path(format!("/api/workspace/{WS}/quick-note/{NOTE}"));
        then.status(404)
            .json_body(json!({"code": 1, "message": "refused"}));
    });
    server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("/api/workspace/{WS}/quick-note/{NOTE}"));
        then.status(404)
            .json_body(json!({"code": 1, "message": "also refused"}));
    });
    let ctx = ctx_for(&server).await;
    let error = run_note(&ctx, note_cmd(&["add", "--content", "eggs"]))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("refused"), "{error}");
    assert!(
        error.contains(&format!("empty quick note {NOTE}")),
        "{error}"
    );
}
