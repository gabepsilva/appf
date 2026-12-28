use std::collections::BTreeMap;
use std::sync::Arc;

use appf_doc::comment::{self, AddCommentArgs, Anchor, Show};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::{TextPrelim, YChange};
use yrs::types::Attrs;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, Out, Text, TextRef, Transact};

mod common;
use common::*;

const ROOT: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const OTHER: &str = "aaaaaaaa-0000-4000-8000-000000000002";
const REPLY: &str = "aaaaaaaa-0000-4000-8000-000000000003";

fn block(id: &str, ty: &str, ext: Option<&str>) -> MapPrelim {
    MapPrelim::from_iter(vec![
        ("id", In::from(id)),
        ("ty", In::from(ty)),
        ("parent", In::from("page")),
        ("children", In::from(format!("k-{id}"))),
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
    blocks.insert(&mut txn, "page", block("page", "page", None));
    for (id, ty, text) in [
        ("para", "paragraph", Some("A plain word and a bold word.")),
        ("code", "code", Some("let word = 1;")),
        ("pic", "image", None),
        ("blank", "paragraph", Some("   ")),
    ] {
        let ext = text.map(|_| format!("t-{id}"));
        blocks.insert(&mut txn, id, block(id, ty, ext.as_deref()));
        if let (Some(ext), Some(text)) = (&ext, text) {
            tm.insert(&mut txn, ext.as_str(), TextPrelim::new(text));
        }
        cm.insert(&mut txn, format!("k-{id}"), ArrayPrelim::default());
    }
    cm.insert(
        &mut txn,
        "k-page",
        ArrayPrelim::from(["para", "code", "pic", "blank"].map(In::from).to_vec()),
    );
    drop(txn);
    let text = text_ref(&doc, "para");
    let bold: Attrs = [(Arc::<str>::from("bold"), Any::Bool(true))]
        .into_iter()
        .collect();
    text.format(&mut doc.transact_mut(), 19, 4, bold);
    doc
}

fn text_ref(doc: &Doc, id: &str) -> TextRef {
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let Some(Out::YMap(document)) = data.get(&txn, "document") else {
        panic!("document")
    };
    let Some(Out::YMap(meta)) = document.get(&txn, "meta") else {
        panic!("meta")
    };
    let Some(Out::YMap(tm)) = meta.get(&txn, "text_map") else {
        panic!("text_map")
    };
    let Some(Out::YText(text)) = tm.get(&txn, &format!("t-{id}")) else {
        panic!("text")
    };
    text
}

fn delta(doc: &Doc, id: &str) -> Vec<(String, Value)> {
    let text = text_ref(doc, id);
    let txn = doc.transact();
    text.diff(&txn, YChange::identity)
        .into_iter()
        .map(|piece| {
            let attrs = piece
                .attributes
                .map(|a| {
                    a.iter()
                        .map(|(k, v)| (k.to_string(), serde_json::to_value(v).unwrap()))
                        .collect::<serde_json::Map<_, _>>()
                })
                .unwrap_or_default();
            (piece.insert.to_string(&txn), Value::Object(attrs))
        })
        .collect()
}

#[test]
fn the_second_word_gets_the_comment_id_as_the_web_app_marks_a_selection() {
    let doc = sample_doc();
    let span = comment::add_anchor(&doc, "para", Some("word"), 2, ROOT).unwrap();
    assert_eq!(span.quoted, "word");
    assert_eq!(
        delta(&doc, "para"),
        vec![
            ("A plain word and a ".to_string(), json!({})),
            ("bold".to_string(), json!({"bold": true})),
            (" ".to_string(), json!({})),
            ("word".to_string(), json!({"comment-ids": [ROOT]})),
            (".".to_string(), json!({})),
        ]
    );
}

#[test]
fn a_comment_over_marked_text_keeps_the_marks_and_the_ids_already_there() {
    let doc = sample_doc();
    comment::add_anchor(&doc, "para", Some("bold word"), 1, ROOT).unwrap();
    comment::add_anchor(&doc, "para", None, 1, OTHER).unwrap();
    assert_eq!(
        delta(&doc, "para"),
        vec![
            (
                "A plain word and a ".to_string(),
                json!({"comment-ids": [OTHER]})
            ),
            (
                "bold".to_string(),
                json!({"bold": true, "comment-ids": [ROOT, OTHER]})
            ),
            (" word".to_string(), json!({"comment-ids": [ROOT, OTHER]})),
            (".".to_string(), json!({"comment-ids": [OTHER]})),
        ]
    );
    let anchors = comment::anchors(&doc).unwrap();
    assert_eq!(
        anchors[ROOT],
        Anchor {
            block_id: "para".into(),
            quoted: "bold word".into()
        }
    );
    assert_eq!(anchors[OTHER].quoted, "A plain word and a bold word.");
}

#[test]
fn removing_an_anchor_leaves_the_other_comment_and_the_bold() {
    let doc = sample_doc();
    comment::add_anchor(&doc, "para", Some("bold word"), 1, ROOT).unwrap();
    comment::add_anchor(&doc, "para", Some("word"), 2, OTHER).unwrap();
    assert!(comment::remove_anchor(&doc, ROOT).unwrap());
    assert_eq!(
        delta(&doc, "para"),
        vec![
            ("A plain word and a ".to_string(), json!({})),
            ("bold".to_string(), json!({"bold": true})),
            (" ".to_string(), json!({})),
            ("word".to_string(), json!({"comment-ids": [OTHER]})),
            (".".to_string(), json!({})),
        ]
    );
    assert!(!comment::remove_anchor(&doc, ROOT).unwrap());
}

#[test]
fn text_that_cannot_take_a_comment_is_refused_with_the_reason() {
    let doc = sample_doc();
    let cases = [
        ("para", Some("absent"), 1, "does not hold 'absent'"),
        ("para", Some("word"), 3, "'word' is 2 time(s)"),
        ("code", None, 1, "code block takes no comment"),
        ("pic", None, 1, "`image` block with no text"),
        ("blank", None, 1, "no text to comment on"),
        ("nope", None, 1, "not in this document"),
    ];
    for (block, on, nth, want) in cases {
        let err = comment::add_anchor(&doc, block, on, nth, ROOT)
            .expect_err(want)
            .to_string();
        assert!(err.contains(want), "{block}: {err}");
    }
    assert!(comment::anchors(&doc).unwrap().is_empty());
}

fn server_comment(id: &str, reply_to: Option<&str>, created: &str, resolved: bool) -> Value {
    json!({
        "user": {"uuid": "u1", "name": "Ann", "avatar_url": null},
        "comment_id": id, "view_id": DOC, "block_id": "para",
        "content": format!("text of {id}"), "reply_comment_id": reply_to,
        "is_resolved": resolved, "is_deleted": false, "can_be_deleted": true,
        "created_at": created, "updated_at": created,
    })
}

#[test]
fn threads_follow_the_panel_newest_first_replies_oldest_first_and_the_filter() {
    let comments = vec![
        server_comment(ROOT, None, "2026-01-01T10:00:00Z", false),
        server_comment(OTHER, None, "2026-01-02T10:00:00Z", true),
        server_comment(REPLY, Some(ROOT), "2026-01-03T10:00:00Z", false),
        server_comment("early-reply", Some(ROOT), "2026-01-01T11:00:00Z", false),
        server_comment("no-anchor", None, "2026-01-04T10:00:00Z", false),
    ];
    let mut gone = server_comment("gone", None, "2026-01-05T10:00:00Z", false);
    gone["is_deleted"] = json!(true);
    let comments = [comments, vec![gone]].concat();
    let anchors: BTreeMap<String, Anchor> = [ROOT, OTHER, "gone"]
        .into_iter()
        .map(|id| {
            (
                id.to_string(),
                Anchor {
                    block_id: "para".into(),
                    quoted: format!("on {id}"),
                },
            )
        })
        .collect();
    let ids = |show| -> Vec<String> {
        comment::threads(&comments, &anchors, show)
            .iter()
            .map(|t| t["comment_id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(Show::Open), vec![ROOT]);
    assert_eq!(ids(Show::Resolved), vec![OTHER]);
    assert_eq!(ids(Show::All), vec![OTHER, ROOT]);
    let open = comment::threads(&comments, &anchors, Show::Open);
    assert_eq!(open[0]["quoted_text"], format!("on {ROOT}"));
    assert_eq!(open[0]["author"], "Ann");
    let replies: Vec<&str> = open[0]["replies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["comment_id"].as_str().unwrap())
        .collect();
    assert_eq!(replies, vec!["early-reply", REPLY]);
}

fn comment_path() -> String {
    format!("/api/workspace/{WS}/document/{DOC}/inline-comment")
}

async fn mock_list(server: &MockServer, comments: Vec<Value>) {
    server
        .mock_async(|when, then| {
            when.method(GET).path(comment_path());
            then.status(200).json_body(ok(json!({
                "comments": comments, "has_more": false, "next_offset": null,
            })));
        })
        .await;
}

fn add_args(on: Option<&str>) -> AddCommentArgs {
    AddCommentArgs {
        path: DOC.into(),
        block_id: "para".into(),
        content: "  Is this right?  ".into(),
        on: on.map(str::to_string),
        nth: 1,
    }
}

#[tokio::test]
async fn add_creates_the_comment_then_marks_the_words_with_its_id() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let pushed = mock_web_update(&server).await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("{}/v2", comment_path()))
                .json_body(json!({
                    "content": "Is this right?", "block_id": "para",
                    "mentioned_user_uuids": [],
                }));
            then.status(200).json_body(ok(json!({"comment_id": ROOT})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = comment::add(&ctx, &add_args(Some("plain word")))
        .await
        .expect("add");
    create.assert_async().await;
    assert_eq!(out["comment_id"], ROOT);
    assert_eq!(out["quoted_text"], "plain word");
    let bodies = pushed.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1);
    let after = apply_pushed(&original, &bodies[0]);
    assert_eq!(
        delta(&after, "para")[1],
        ("plain word".to_string(), json!({"comment-ids": [ROOT]}))
    );
}

#[tokio::test]
async fn a_refused_add_sends_nothing() {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &sample_doc()).await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST).path(format!("{}/v2", comment_path()));
            then.status(200).json_body(ok(json!({"comment_id": ROOT})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let err = comment::add(&ctx, &add_args(Some("absent")))
        .await
        .expect_err("absent words")
        .to_string();
    assert!(err.contains("does not hold"), "{err}");
    let mut empty = add_args(None);
    empty.content = "   ".into();
    let err = comment::add(&ctx, &empty)
        .await
        .expect_err("empty")
        .to_string();
    assert!(err.contains("no text"), "{err}");
    create.assert_calls_async(0).await;
}

#[tokio::test]
async fn a_comment_whose_mark_is_not_saved_is_deleted_again() {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &sample_doc()).await;
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}/web-update"));
            then.status(500)
                .json_body(json!({"code": 1, "message": "down"}));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(POST).path(format!("{}/v2", comment_path()));
            then.status(200).json_body(ok(json!({"comment_id": ROOT})));
        })
        .await;
    let undo = server
        .mock_async(|when, then| {
            when.method(DELETE)
                .path(comment_path())
                .json_body(json!({"comment_id": ROOT}));
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let err = comment::add(&ctx, &add_args(None))
        .await
        .expect_err("push fails")
        .to_string();
    assert!(err.contains("deleted again"), "{err}");
    undo.assert_async().await;
}

#[tokio::test]
async fn a_reply_names_the_first_comment_of_the_thread_and_its_block() {
    let server = MockServer::start_async().await;
    mock_list(
        &server,
        vec![
            server_comment(ROOT, None, "2026-01-01T10:00:00Z", false),
            server_comment(REPLY, Some(ROOT), "2026-01-01T11:00:00Z", false),
        ],
    )
    .await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("{}/v2", comment_path()))
                .json_body(json!({
                    "content": "Agreed", "block_id": "para",
                    "reply_comment_id": ROOT, "mentioned_user_uuids": [],
                }));
            then.status(200).json_body(ok(json!({"comment_id": OTHER})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = comment::reply(&ctx, DOC, REPLY, "Agreed")
        .await
        .expect("reply");
    create.assert_async().await;
    assert_eq!(out["reply_to"], ROOT);
    assert_eq!(out["comment_id"], OTHER);
}

#[tokio::test]
async fn resolve_takes_a_thread_and_refuses_a_reply_a_resolved_thread_takes_no_reply() {
    let server = MockServer::start_async().await;
    mock_list(
        &server,
        vec![
            server_comment(ROOT, None, "2026-01-01T10:00:00Z", false),
            server_comment(REPLY, Some(ROOT), "2026-01-01T11:00:00Z", false),
            server_comment(OTHER, None, "2026-01-02T10:00:00Z", true),
        ],
    )
    .await;
    let resolve = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("{}/resolve", comment_path()))
                .json_body(json!({"comment_id": ROOT, "is_resolved": true}));
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let ctx = ctx_for(&server).await;
    comment::resolve(&ctx, DOC, ROOT, true)
        .await
        .expect("resolve");
    resolve.assert_async().await;
    let err = comment::resolve(&ctx, DOC, REPLY, true)
        .await
        .expect_err("a reply")
        .to_string();
    assert!(
        err.contains(&format!("give its first comment, {ROOT}")),
        "{err}"
    );
    let err = comment::reply(&ctx, DOC, OTHER, "Late")
        .await
        .expect_err("resolved")
        .to_string();
    assert!(err.contains("--reopen"), "{err}");
    let err = comment::resolve(&ctx, DOC, "missing", true)
        .await
        .expect_err("unknown")
        .to_string();
    assert!(err.contains("No comment missing"), "{err}");
}

#[tokio::test]
async fn delete_removes_the_comment_and_its_mark_on_the_text() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    comment::add_anchor(&original, "para", Some("word"), 1, ROOT).unwrap();
    mock_collab_get(&server, &original).await;
    let pushed = mock_web_update(&server).await;
    mock_list(
        &server,
        vec![server_comment(ROOT, None, "2026-01-01T10:00:00Z", false)],
    )
    .await;
    let delete = server
        .mock_async(|when, then| {
            when.method(DELETE)
                .path(comment_path())
                .json_body(json!({"comment_id": ROOT}));
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = comment::delete(&ctx, DOC, ROOT).await.expect("delete");
    delete.assert_async().await;
    assert_eq!(out["mark_removed"], true);
    let bodies: Vec<Value> = pushed.lock().unwrap().clone();
    let after = apply_pushed(&original, bodies.last().expect("a push"));
    assert!(comment::anchors(&after).unwrap().is_empty());
}

#[tokio::test]
async fn list_reads_every_page_of_the_server() {
    let server = MockServer::start_async().await;
    let doc = sample_doc();
    comment::add_anchor(&doc, "para", Some("word"), 1, ROOT).unwrap();
    comment::add_anchor(&doc, "para", Some("bold"), 1, OTHER).unwrap();
    mock_collab_get(&server, &doc).await;
    let first = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(comment_path())
                .query_param("offset", "0");
            then.status(200).json_body(ok(json!({
                "comments": [server_comment(ROOT, None, "2026-01-01T10:00:00Z", false)],
                "has_more": true, "next_offset": 1,
            })));
        })
        .await;
    let second = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(comment_path())
                .query_param("offset", "1");
            then.status(200).json_body(ok(json!({
                "comments": [server_comment(OTHER, None, "2026-01-02T10:00:00Z", false)],
                "has_more": false, "next_offset": null,
            })));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = comment::list(&ctx, DOC, Show::Open).await.expect("list");
    first.assert_async().await;
    second.assert_async().await;
    let quoted: Vec<&str> = out["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["quoted_text"].as_str().unwrap())
        .collect();
    assert_eq!(quoted, vec!["bold", "word"]);
}

async fn mock_refused_push(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}/web-update"));
            then.status(200)
                .json_body(json!({"code": 1012, "message": "not allowed to Write"}));
        })
        .await;
}

async fn mock_created_comment(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(POST).path(format!("{}/v2", comment_path()));
            then.status(200).json_body(ok(json!({"comment_id": ROOT})));
        })
        .await;
}

#[tokio::test]
async fn someone_who_can_only_comment_sends_the_mark_to_the_anchor_address() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    mock_refused_push(&server).await;
    mock_created_comment(&server).await;
    let anchor = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("{}/anchor", comment_path()))
                .json_body_includes(json!({"comment_id": ROOT}).to_string())
                .body_includes("\"doc_state\":[");
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let undo = server
        .mock_async(|when, then| {
            when.method(DELETE).path(comment_path());
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = comment::add(&ctx, &add_args(Some("plain word")))
        .await
        .expect("add");
    assert_eq!(out["comment_id"], ROOT);
    anchor.assert_async().await;
    undo.assert_calls_async(0).await;
}

#[tokio::test]
async fn a_comment_that_can_be_neither_marked_nor_deleted_is_named() {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &sample_doc()).await;
    mock_refused_push(&server).await;
    mock_created_comment(&server).await;
    server
        .mock_async(|when, then| {
            when.method(PUT).path(format!("{}/anchor", comment_path()));
            then.status(200)
                .json_body(json!({"code": 1012, "message": "no mark"}));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(DELETE).path(comment_path());
            then.status(500)
                .json_body(json!({"code": 1, "message": "down"}));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let err = comment::add(&ctx, &add_args(None))
        .await
        .expect_err("refused")
        .to_string();
    assert!(!err.contains("deleted again:"), "{err}");
    assert!(
        err.contains(&format!("comment {ROOT} is still on the server")),
        "{err}"
    );
}
