use std::sync::{Arc, Mutex};

use appf_core::collab::{decode_document, Document};
use appf_core::delta::DeltaOp;
use appf_doc::blank::{
    blank_lines_of_a_page_with_nothing_else, blank_start, blank_state, first_paragraph_id,
    BlankState,
};
use appf_doc::edit::dangling_ids;
use appf_doc::ops;
use httpmock::prelude::*;
use httpmock::{HttpMockRequest, HttpMockResponse};
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::updates::decoder::Decode;
use yrs::{ArrayPrelim, Doc, In, Map, MapPrelim, Out, Transact, Update};

mod common;
use common::*;

const ROW: &str = "a0000009-0000-4000-8000-000000000009";
const ROW_DOC: &str = "4ea24bab-0bdd-5d29-a40a-9232816861de";

type Paragraph = (&'static str, &'static str);

const BLANK: Paragraph = (FIRST, "");
const ROW_BLANK: Paragraph = ("LR1m1IpD-W", "");
const ADDED: Paragraph = ("added", "New text");

fn page_of(paragraphs: &[Paragraph]) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let children = meta.insert(&mut txn, "children_map", empty_map());
    let texts = meta.insert(&mut txn, "text_map", empty_map());
    let block = |id: &str, ty: &str, parent: &str| {
        MapPrelim::from_iter(vec![
            ("id", In::from(id)),
            ("ty", In::from(ty)),
            ("parent", In::from(parent)),
            ("children", In::from(id)),
            ("data", In::from("{}")),
            ("external_id", In::from(id)),
            ("external_type", In::from("text")),
        ])
    };
    blocks.insert(&mut txn, "page", block("page", "page", ""));
    for (id, text) in paragraphs {
        blocks.insert(&mut txn, *id, block(id, "paragraph", "page"));
        texts.insert(&mut txn, *id, TextPrelim::new(*text));
        children.insert(&mut txn, *id, ArrayPrelim::from(Vec::<In>::new()));
    }
    let ids: Vec<In> = paragraphs.iter().map(|(id, _)| In::from(*id)).collect();
    children.insert(&mut txn, "page", ArrayPrelim::from(ids));
    drop(txn);
    doc
}

fn answer(status: u16, body: &Value) -> HttpMockResponse {
    HttpMockResponse::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(body.to_string())
        .build()
}

fn shows(paragraphs: &[Paragraph]) -> Value {
    ok(json!({"doc_state": full_state(&page_of(paragraphs)), "state_vector": []}))
}

fn refused() -> (u16, Value) {
    (403, json!({"code": 1012, "message": "not allowed"}))
}

#[derive(Clone)]
struct Answers {
    appends_taken: usize,
    read_before_append: (u16, Value),
    read_after_append: (u16, Value),
    append: (u16, Value),
    push: (u16, Value),
}

fn page_changes(before: &[Paragraph], after: &[Paragraph]) -> Answers {
    Answers {
        appends_taken: usize::MAX,
        read_before_append: (200, shows(before)),
        read_after_append: (200, shows(after)),
        append: (200, ok(Value::Null)),
        push: (200, ok(Value::Null)),
    }
}

type Calls = Arc<Mutex<Vec<(&'static str, Value)>>>;

fn names(calls: &Calls) -> Vec<&'static str> {
    calls
        .lock()
        .unwrap()
        .iter()
        .map(|(name, _)| *name)
        .collect()
}

async fn serve(server: &MockServer, doc_id: &str, answers: Answers) -> Calls {
    let calls: Calls = Arc::default();
    let record = |name: &'static str| {
        let calls = calls.clone();
        move |req: &HttpMockRequest| {
            let body = serde_json::from_slice(req.body().as_ref()).unwrap_or(Value::Null);
            calls.lock().unwrap().push((name, body));
        }
    };
    let (seen, note_read) = (calls.clone(), record("read"));
    let (first, later) = (answers.read_before_append, answers.read_after_append);
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{doc_id}"))
                .query_param("collab_type", "0");
            then.respond_with(move |req| {
                note_read(req);
                let written = names(&seen);
                let (status, body) = if written.contains(&"append") || written.contains(&"push") {
                    &later
                } else {
                    &first
                };
                answer(*status, body)
            });
        })
        .await;
    let (note_append, append) = (record("append"), answers.append);
    let (earlier, appends_taken) = (calls.clone(), answers.appends_taken);
    server
        .mock_async(|when, then| {
            when.method(POST).path(format!(
                "/api/workspace/{WS}/page-view/{doc_id}/append-block"
            ));
            then.respond_with(move |req| {
                let taken = names(&earlier)
                    .iter()
                    .filter(|name| **name == "append")
                    .count();
                note_append(req);
                let (status, body) = if taken < appends_taken {
                    append.clone()
                } else {
                    refused()
                };
                answer(status, &body)
            });
        })
        .await;
    let (note_push, push) = (record("push"), answers.push);
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{doc_id}/web-update"));
            then.respond_with(move |req| {
                note_push(req);
                answer(push.0, &push.1)
            });
        })
        .await;
    calls
}

fn bytes_in(data: &Value) -> Vec<u8> {
    serde_json::from_value(data["doc_state"].clone()).expect("doc_state bytes")
}

fn after_push(answers: &Answers, calls: &Calls) -> Document {
    let calls = calls.lock().unwrap();
    let pushes: Vec<&Value> = calls
        .iter()
        .filter(|(name, _)| *name == "push")
        .map(|(_, body)| body)
        .collect();
    assert_eq!(pushes.len(), 1, "one web-update");
    assert_eq!(pushes[0]["collab_type"], 0);
    let after = Doc::new();
    let mut txn = after.transact_mut();
    for update in [
        bytes_in(&answers.read_after_append.1["data"]),
        bytes_in(pushes[0]),
    ] {
        txn.apply_update(Update::decode_v1(&update).unwrap())
            .unwrap();
    }
    drop(txn);
    decode_document(&full_state(&after)).expect("decode")
}

fn assert_blank_is_gone(document: &Document) {
    assert_eq!(document.children_map["page"], vec!["added".to_string()]);
    assert!(!document.blocks.contains_key(FIRST));
    assert!(!document.children_map.contains_key(FIRST));
    assert!(!document.text_map.contains_key(FIRST));
    assert_eq!(document.text_map["added"], vec![DeltaOp::plain("New text")]);
    assert!(dangling_ids(document).is_empty());
}

#[test]
fn a_blank_counts_as_above_content_only_while_it_is_empty_first_and_followed() {
    let state =
        |paragraphs: &[Paragraph]| blank_state(&page_of(paragraphs), &[FIRST.to_string()]).unwrap();
    assert_eq!(
        state(&[BLANK, ADDED]),
        BlankState::AboveOtherBlocks(vec![FIRST.to_string()])
    );
    assert_eq!(state(&[BLANK]), BlankState::Alone);
    assert_eq!(
        state(&[(FIRST, "typed"), ADDED]),
        BlankState::NoLongerBlankOnTop
    );
    assert_eq!(state(&[ADDED, BLANK]), BlankState::NoLongerBlankOnTop);
    assert_eq!(
        state(&[("other", ""), ADDED]),
        BlankState::NoLongerBlankOnTop
    );
    assert_eq!(state(&[]), BlankState::NoLongerBlankOnTop);
}

#[tokio::test]
async fn append_on_a_blank_page_takes_the_place_of_the_empty_paragraph() {
    let server = MockServer::start_async().await;
    let answers = page_changes(&[BLANK], &[BLANK, ADDED]);
    let calls = serve(&server, DOC, answers.clone()).await;
    let ctx = ctx_for(&server).await;
    let out = ops::append(&ctx, DOC, "New text").await.expect("append");
    assert_eq!(
        out,
        json!({"view_id": DOC, "block_count": 1, "replaced_empty_paragraph": FIRST})
    );
    assert_eq!(names(&calls), ["read", "append", "read", "push"]);
    assert_blank_is_gone(&after_push(&answers, &calls));
}

#[tokio::test]
async fn several_blocks_are_all_appended_before_the_one_removal() {
    let server = MockServer::start_async().await;
    let calls = serve(&server, DOC, page_changes(&[BLANK], &[BLANK, ADDED])).await;
    let ctx = ctx_for(&server).await;
    let out = ops::append(&ctx, DOC, "# Title\n\nNew text\n")
        .await
        .expect("append");
    assert_eq!(out["block_count"], 2);
    assert_eq!(names(&calls), ["read", "append", "append", "read", "push"]);
}

#[tokio::test]
async fn append_to_a_page_with_content_reads_once_and_pushes_nothing() {
    for before in [
        vec![(FIRST, "Keep me")],
        vec![("second", ""), ("first", "Keep me")],
        vec![],
    ] {
        let server = MockServer::start_async().await;
        let calls = serve(&server, DOC, page_changes(&before, &[BLANK, ADDED])).await;
        let ctx = ctx_for(&server).await;
        let out = ops::append(&ctx, DOC, "New text").await.expect("append");
        assert_eq!(out, json!({"view_id": DOC, "block_count": 1}), "{before:?}");
        assert_eq!(names(&calls), ["read", "append"], "{before:?}");
    }
}

#[tokio::test]
async fn a_paragraph_that_was_filled_moved_or_removed_meanwhile_is_left_alone() {
    for after in [
        vec![(FIRST, "typed"), ADDED],
        vec![ADDED, BLANK],
        vec![ADDED],
    ] {
        let server = MockServer::start_async().await;
        let calls = serve(&server, DOC, page_changes(&[BLANK], &after)).await;
        let ctx = ctx_for(&server).await;
        let out = ops::append(&ctx, DOC, "New text").await.expect("append");
        assert_eq!(out, json!({"view_id": DOC, "block_count": 1}), "{after:?}");
        assert_eq!(names(&calls), ["read", "append", "read"], "{after:?}");
    }
}

#[tokio::test]
async fn append_succeeds_once_with_a_note_when_the_clean_up_fails() {
    let good = page_changes(&[BLANK], &[BLANK, ADDED]);
    let cases = [
        (
            Answers {
                push: refused(),
                ..good.clone()
            },
            vec!["read", "append", "read", "push"],
        ),
        (
            Answers {
                read_after_append: refused(),
                ..good
            },
            vec!["read", "append", "read"],
        ),
        (
            page_changes(&[BLANK], &[BLANK]),
            vec!["read", "append", "read"],
        ),
    ];
    for (answers, expected) in cases {
        let server = MockServer::start_async().await;
        let calls = serve(&server, DOC, answers).await;
        let ctx = ctx_for(&server).await;
        let out = ops::append(&ctx, DOC, "New text").await.expect("append");
        assert_eq!(out["block_count"], 1);
        assert_eq!(out.get("replaced_empty_paragraph"), None);
        let note = out["note"].as_str().expect("a note");
        assert!(
            note.contains("The text was added") && note.contains(FIRST),
            "{note}"
        );
        assert_eq!(names(&calls), expected);
    }
}

#[tokio::test]
async fn append_still_works_when_the_document_cannot_be_read_first() {
    let unreadable = (
        200,
        ok(json!({"doc_state": [255, 255, 255], "state_vector": []})),
    );
    for first_read in [refused(), unreadable] {
        let server = MockServer::start_async().await;
        let answers = Answers {
            read_before_append: first_read,
            ..page_changes(&[BLANK], &[BLANK, ADDED])
        };
        let calls = serve(&server, DOC, answers).await;
        let ctx = ctx_for(&server).await;
        let out = ops::append(&ctx, DOC, "New text").await.expect("append");
        assert_eq!(out["block_count"], 1);
        assert_eq!(out.get("replaced_empty_paragraph"), None);
        assert!(out["note"]
            .as_str()
            .expect("a note")
            .contains("could not be read first"));
        assert_eq!(names(&calls), ["read", "append"]);
    }
}

#[tokio::test]
async fn a_failed_append_is_an_error_and_keeps_the_empty_paragraph() {
    let server = MockServer::start_async().await;
    let answers = Answers {
        append: refused(),
        ..page_changes(&[BLANK], &[BLANK, ADDED])
    };
    let calls = serve(&server, DOC, answers).await;
    let ctx = ctx_for(&server).await;
    let error = ops::append(&ctx, DOC, "New text")
        .await
        .expect_err("the append fails");
    assert!(
        error
            .to_string()
            .contains("Append stopped after 0 of 1 block(s)"),
        "{error}"
    );
    assert!(!error.to_string().contains("a second time"), "{error}");
    assert_eq!(names(&calls), ["read", "append"]);
}

#[tokio::test]
async fn an_append_that_stops_on_the_way_still_removes_the_blank_and_says_not_to_repeat_it() {
    let server = MockServer::start_async().await;
    let answers = Answers {
        appends_taken: 1,
        ..page_changes(&[BLANK], &[BLANK, ADDED])
    };
    let calls = serve(&server, DOC, answers.clone()).await;
    let ctx = ctx_for(&server).await;
    let error = ops::append(&ctx, DOC, "New text\n\nMore\n\nLast\n")
        .await
        .expect_err("the second block is refused")
        .to_string();
    assert!(
        error.contains("Append stopped after 1 of 3 block(s)"),
        "{error}"
    );
    assert!(
        error.contains("the same command would add it a second time"),
        "{error}"
    );
    assert!(error.contains("append only the rest"), "{error}");
    assert_eq!(names(&calls), ["read", "append", "append", "read", "push"]);
    assert_blank_is_gone(&after_push(&answers, &calls));
}

#[test]
fn an_empty_paragraph_with_a_style_of_its_own_is_not_blank() {
    let first_holds = |data: &str| {
        let doc = page_of(&[BLANK]);
        let root = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(document)) = root.get(&txn, "document") else {
            panic!("document")
        };
        let Some(Out::YMap(blocks)) = document.get(&txn, "blocks") else {
            panic!("blocks")
        };
        let Some(Out::YMap(block)) = blocks.get(&txn, FIRST) else {
            panic!("block")
        };
        block.insert(&mut txn, "data", data);
        drop(txn);
        blank_start(&doc, DOC).unwrap().is_some()
    };
    for plain in [
        "",
        "{}",
        r#"{"delta":[]}"#,
        r#"{"delta":[],"align":"left","textDirection":null,"indent":0,"bgColor":""}"#,
    ] {
        assert!(first_holds(plain), "{plain}");
    }
    for styled in [
        r#"{"align":"center"}"#,
        r#"{"bgColor":"0xffff0000"}"#,
        r#"{"textDirection":"rtl"}"#,
        r#"{"indent":2}"#,
        r#"{"delta":[{"insert":"x"}]}"#,
        "not json",
    ] {
        assert!(!first_holds(styled), "{styled}");
    }
}

#[tokio::test]
async fn append_to_a_new_row_body_takes_the_place_of_its_empty_paragraph() {
    let server = MockServer::start_async().await;
    let answers = page_changes(&[ROW_BLANK], &[ROW_BLANK, ADDED]);
    let calls = serve(&server, ROW_DOC, answers.clone()).await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!(
                "/api/workspace/{WS}/collab/{ROW_DOC}/collab-exists"
            ));
            then.status(200).json_body(ok(json!({"exists": true})));
        })
        .await;
    let row = Doc::new();
    row.get_or_insert_map("data")
        .insert(&mut row.transact_mut(), "data", empty_map());
    let row_state = full_state(&row);
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}"))
                .query_param("collab_type", "4");
            then.status(200)
                .json_body(ok(json!({"doc_state": row_state, "state_vector": []})));
        })
        .await;
    let marked = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/web-update"));
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = ops::append(&ctx, &format!("row:{ROW}"), "New text")
        .await
        .expect("append");
    assert_eq!(out["view_id"], ROW_DOC);
    assert_eq!(out["replaced_empty_paragraph"], ROW_BLANK.0);
    assert_eq!(names(&calls), ["read", "append", "read", "push"]);
    assert_blank_is_gone(&after_push(&answers, &calls));
    marked.assert_async().await;
}

fn after_pushes(answers: &Answers, calls: &Calls) -> Document {
    let after = Doc::new();
    let mut txn = after.transact_mut();
    let pushed = calls.lock().unwrap();
    let pushes = pushed
        .iter()
        .filter(|(name, _)| *name == "push")
        .map(|(_, body)| bytes_in(body));
    let served = bytes_in(&answers.read_before_append.1["data"]);
    for update in std::iter::once(served).chain(pushes) {
        txn.apply_update(Update::decode_v1(&update).unwrap())
            .unwrap();
    }
    drop(txn);
    decode_document(&full_state(&after)).expect("decode")
}

fn outline(document: &Document, id: &str) -> String {
    let block = &document.blocks[id];
    let text: String = block
        .external_id
        .as_ref()
        .and_then(|key| document.text_map.get(key))
        .map(|ops| ops.iter().map(|op| op.insert.as_str()).collect())
        .unwrap_or_default();
    let inside: Vec<String> = document.children_map[&block.children]
        .iter()
        .map(|child| outline(document, child))
        .collect();
    if inside.is_empty() {
        text
    } else {
        format!("{text}({})", inside.join(" "))
    }
}

const KEPT: Paragraph = (FIRST, "Keep me");

#[tokio::test]
async fn a_list_the_endpoint_would_reorder_is_written_in_order_by_an_edit_of_the_document() {
    for (markdown, kind) in [
        ("- a\n  - a1\n    - a1x\n  - a2\n  - a3\n", "bulleted_list"),
        (
            "1. a\n  1. a1\n    1. a1x\n  2. a2\n  3. a3\n",
            "numbered_list",
        ),
        (
            "- [ ] a\n  - [ ] a1\n    - [x] a1x\n  - [ ] a2\n  - [ ] a3\n",
            "todo_list",
        ),
    ] {
        let server = MockServer::start_async().await;
        let answers = page_changes(&[KEPT], &[KEPT]);
        let calls = serve(&server, DOC, answers.clone()).await;
        let ctx = ctx_for(&server).await;
        let out = ops::append(&ctx, DOC, &format!("before\n\n{markdown}\nafter\n"))
            .await
            .expect("append");
        assert_eq!(out, json!({"view_id": DOC, "block_count": 3}), "{kind}");
        assert_eq!(
            names(&calls),
            ["read", "read", "push", "push", "push"],
            "{kind}"
        );
        let document = after_pushes(&answers, &calls);
        assert_eq!(
            outline(&document, "page"),
            "(Keep me before a(a1(a1x) a2 a3) after)",
            "{kind}"
        );
        let list = &document.children_map["page"][2];
        assert_eq!(document.blocks[list].ty, kind);
        assert!(dangling_ids(&document).is_empty(), "{kind}");
    }
}

#[tokio::test]
async fn a_list_the_endpoint_keeps_in_order_still_goes_through_the_endpoint() {
    let server = MockServer::start_async().await;
    let calls = serve(&server, DOC, page_changes(&[KEPT], &[KEPT])).await;
    let ctx = ctx_for(&server).await;
    let out = ops::append(&ctx, DOC, "- a\n  - a1\n  - a2\n    - a2x\n")
        .await
        .expect("append");
    assert_eq!(out["block_count"], 1);
    assert_eq!(names(&calls), ["read", "append"]);
}

#[tokio::test]
async fn a_nested_list_on_a_blank_page_takes_the_place_of_the_empty_paragraph() {
    let server = MockServer::start_async().await;
    let list: Paragraph = ("added", "a");
    let answers = page_changes(&[BLANK], &[BLANK, list]);
    let calls = serve(&server, DOC, answers.clone()).await;
    let ctx = ctx_for(&server).await;
    let out = ops::append(&ctx, DOC, "- a\n  - a1\n    - a1x\n  - a2\n")
        .await
        .expect("append");
    assert_eq!(out["replaced_empty_paragraph"], FIRST);
    assert_eq!(names(&calls), ["read", "read", "push", "read", "push"]);
    let list = outline(&after_pushes(&answers, &calls), "page");
    assert!(list.ends_with("a(a1(a1x) a2))"), "{list}");
}

#[tokio::test]
async fn a_refused_edit_of_the_document_is_an_append_that_stopped() {
    let server = MockServer::start_async().await;
    let answers = Answers {
        push: refused(),
        ..page_changes(&[KEPT], &[KEPT])
    };
    let calls = serve(&server, DOC, answers).await;
    let ctx = ctx_for(&server).await;
    let error = ops::append(&ctx, DOC, "- a\n  - a1\n    - a1x\n  - a2\n")
        .await
        .expect_err("the edit is refused")
        .to_string();
    assert!(
        error.contains("Append stopped after 0 of 1 block(s)"),
        "{error}"
    );
    assert_eq!(names(&calls), ["read", "read", "push"]);
}

#[test]
fn the_first_paragraph_of_a_new_page_has_the_id_the_server_gives_it() {
    for (document, first) in [
        ("db8f848f-c0bf-47be-9a74-310306f83e3f", "ONdpoDpgOx"),
        ("eaa5eb2d-68b2-5ae4-b035-46cedcbdd9a0", "MiZsCCqbJe"),
        (DOC, FIRST),
    ] {
        assert_eq!(first_paragraph_id(document), first);
    }
}

#[test]
fn only_a_page_of_nothing_but_empty_paragraphs_counts_as_blank_lines() {
    let blanks = |paragraphs: &[Paragraph]| {
        blank_lines_of_a_page_with_nothing_else(&page_of(paragraphs)).unwrap()
    };
    assert_eq!(blanks(&[BLANK, ("b", "")]), [FIRST, "b"]);
    assert!(blanks(&[]).is_empty());
    assert!(blanks(&[BLANK, ("b", "text"), ("c", "")]).is_empty());
}

const TWO_ADDED_LINES: [Paragraph; 2] = [("a", ""), ("b", "")];

#[tokio::test]
async fn append_keeps_an_empty_line_added_on_purpose_and_says_how_to_remove_it() {
    for before in [
        vec![("a", "")],
        TWO_ADDED_LINES.to_vec(),
        vec![BLANK, ("b", "")],
    ] {
        let server = MockServer::start_async().await;
        let after = [before.clone(), vec![ADDED]].concat();
        let calls = serve(&server, DOC, page_changes(&before, &after)).await;
        let ctx = ctx_for(&server).await;
        let out = ops::append(&ctx, DOC, "New text").await.expect("append");
        assert_eq!(names(&calls), ["read", "append"], "{before:?}");
        assert!(out.get("replaced_empty_paragraph").is_none(), "{out}");
        let ids: Vec<&str> = before.iter().map(|(id, _)| *id).collect();
        let note = out["note"].as_str().expect("a note");
        assert!(note.contains("--replace-blank"), "{note}");
        assert!(
            note.contains(&format!("appf doc rm-block {DOC} {}`", ids.join(" "))),
            "{note}"
        );
    }
}

fn replacing_blank_lines() -> ops::AppendOptions {
    ops::AppendOptions {
        replace_blank: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn replace_blank_puts_the_text_in_place_of_every_blank_line() {
    let server = MockServer::start_async().await;
    let before = [BLANK, ("b", ""), ("c", "")];
    let answers = page_changes(&before, &[BLANK, ("b", ""), ("c", ""), ADDED]);
    let calls = serve(&server, DOC, answers.clone()).await;
    let ctx = ctx_for(&server).await;
    let out = ops::append_with(&ctx, DOC, "New text", replacing_blank_lines())
        .await
        .expect("append");
    assert_eq!(
        out,
        json!({"view_id": DOC, "block_count": 1, "replaced_blank_lines": [FIRST, "b", "c"]})
    );
    assert_eq!(names(&calls), ["read", "append", "read", "push"]);
    assert_blank_is_gone(&after_push(&answers, &calls));
}

#[tokio::test]
async fn replace_blank_keeps_the_blank_lines_of_a_page_with_other_content() {
    let server = MockServer::start_async().await;
    let before = [BLANK, ("b", "Keep me"), ("c", "")];
    let calls = serve(&server, DOC, page_changes(&before, &before)).await;
    let ctx = ctx_for(&server).await;
    let out = ops::append_with(&ctx, DOC, "New text", replacing_blank_lines())
        .await
        .expect("append");
    assert_eq!(out, json!({"view_id": DOC, "block_count": 1}));
    assert_eq!(names(&calls), ["read", "append"]);
}

#[tokio::test]
async fn replace_blank_keeps_a_line_somebody_typed_into_meanwhile() {
    let server = MockServer::start_async().await;
    let answers = page_changes(&TWO_ADDED_LINES, &[("a", ""), ("b", "typed"), ADDED]);
    let calls = serve(&server, DOC, answers.clone()).await;
    let ctx = ctx_for(&server).await;
    let out = ops::append_with(&ctx, DOC, "New text", replacing_blank_lines())
        .await
        .expect("append");
    assert_eq!(out["replaced_blank_lines"], json!(["a"]));
    let document = after_push(&answers, &calls);
    assert_eq!(document.children_map["page"], ["b", "added"]);
}
