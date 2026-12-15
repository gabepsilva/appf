use std::sync::Arc;

use appf_core::delta::DeltaOp;
use appf_doc::modify::{self, set_block_text};
use appf_doc::ops;
use httpmock::prelude::*;
use serde_json::{json, Map as JsonMap, Value};
use yrs::types::text::TextPrelim;
use yrs::types::Attrs;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, MapRef, Out, Text, Transact};

mod common;
use common::*;

fn block(id: &str, ty: &str, parent: &str, data: &str, ext: Option<&str>) -> MapPrelim {
    MapPrelim::from_iter(vec![
        ("id", In::from(id)),
        ("ty", In::from(ty)),
        ("parent", In::from(parent)),
        ("children", In::from(format!("k-{id}"))),
        ("data", In::from(data)),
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
    blocks.insert(&mut txn, "page", block("page", "page", "", "{}", None));
    for (id, ty, parent, data, text) in [
        (
            "head",
            "heading",
            "page",
            r#"{"level":2}"#,
            Some("Old title"),
        ),
        ("para", "paragraph", "page", "{}", Some("First")),
        (
            "todo",
            "todo_list",
            "page",
            r#"{"checked":false,"align":"left"}"#,
            Some("Task"),
        ),
        ("list", "bulleted_list", "page", "{}", Some("Fruit")),
        ("item", "bulleted_list", "list", "{}", Some("Apple")),
        (
            "code",
            "code",
            "page",
            r#"{"language":"rust"}"#,
            Some("let a = 1;"),
        ),
        (
            "pic",
            "image",
            "page",
            r#"{"url":"https://example.com/a.png"}"#,
            None,
        ),
        ("bare", "paragraph", "page", "{}", None),
    ] {
        let ext = text.map(|_| format!("t-{id}"));
        blocks.insert(&mut txn, id, block(id, ty, parent, data, ext.as_deref()));
        if let (Some(ext), Some(text)) = (&ext, text) {
            tm.insert(&mut txn, ext.as_str(), TextPrelim::new(text));
        }
        let kids: Vec<In> = if id == "list" {
            vec![In::from("item")]
        } else {
            vec![]
        };
        cm.insert(&mut txn, format!("k-{id}"), ArrayPrelim::from(kids));
    }
    cm.insert(
        &mut txn,
        "k-page",
        ArrayPrelim::from(
            ["head", "para", "todo", "list", "code", "pic", "bare"]
                .map(In::from)
                .to_vec(),
        ),
    );
    drop(txn);
    doc
}

fn block_ref(doc: &Doc, id: &str) -> MapRef {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let Some(Out::YMap(document)) = root.get(&txn, "document") else {
        panic!("document")
    };
    let Some(Out::YMap(blocks)) = document.get(&txn, "blocks") else {
        panic!("blocks")
    };
    let Some(Out::YMap(block)) = blocks.get(&txn, id) else {
        panic!("block {id}")
    };
    block
}

fn field(doc: &Doc, id: &str, key: &str) -> Option<String> {
    let block = block_ref(doc, id);
    let txn = doc.transact();
    match block.get(&txn, key) {
        Some(Out::Any(Any::String(s))) => Some(s.to_string()),
        _ => None,
    }
}

fn attrs(pairs: &[(&str, Value)]) -> JsonMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

fn refused(doc: &Doc, id: &str, text: Option<&str>, checked: Option<bool>) -> String {
    let before = decoded(doc);
    let message = set_block_text(doc, id, text, checked)
        .unwrap_err()
        .to_string();
    assert_eq!(
        decoded(doc),
        before,
        "a refusal must leave the document as it was"
    );
    message
}

#[test]
fn set_text_replaces_the_whole_text_with_bold_and_a_link() {
    let doc = sample_doc();
    let before = decoded(&doc);
    let change = set_block_text(
        &doc,
        "head",
        Some("The **new** plan, see [the site](https://example.com)"),
        None,
    )
    .unwrap();
    assert_eq!(change.ty, "heading");
    assert_eq!(change.text_id.as_deref(), Some("t-head"));
    let after = decoded(&doc);
    assert_eq!(
        after.text_map["t-head"],
        vec![
            DeltaOp::plain("The "),
            DeltaOp::with_attributes("new", attrs(&[("bold", json!(true))])),
            DeltaOp::plain(" plan, see "),
            DeltaOp::with_attributes("the site", attrs(&[("href", json!("https://example.com"))])),
        ]
    );
    let mut expected = before.clone();
    expected
        .text_map
        .insert("t-head".into(), after.text_map["t-head"].clone());
    assert_eq!(
        after, expected,
        "kind, data, children and every other block stay as they were"
    );
    assert_eq!(after.blocks["head"].data, json!({"level": 2}));
    assert_eq!(field(&doc, "head", "parent").as_deref(), Some("page"));
}

#[test]
fn set_text_keeps_the_blocks_inside_the_block() {
    let doc = sample_doc();
    set_block_text(&doc, "list", Some("Fruit and *nuts*"), None).unwrap();
    let after = decoded(&doc);
    assert_eq!(after.children_map["k-list"], vec!["item".to_string()]);
    assert_eq!(after.text_map["t-item"], vec![DeltaOp::plain("Apple")]);
    assert_eq!(
        after.text_map["t-list"],
        vec![
            DeltaOp::plain("Fruit and "),
            DeltaOp::with_attributes("nuts", attrs(&[("italic", json!(true))])),
        ]
    );
}

#[test]
fn set_text_with_checked_changes_the_text_and_ticks_the_box() {
    let doc = sample_doc();
    let change = set_block_text(&doc, "todo", Some("Write the tests"), Some(true)).unwrap();
    assert_eq!(change.checked, Some(true));
    let after = decoded(&doc);
    assert_eq!(
        after.text_map["t-todo"],
        vec![DeltaOp::plain("Write the tests")]
    );
    assert_eq!(
        after.blocks["todo"].data,
        json!({"checked": true, "align": "left"})
    );
    assert_eq!(after.blocks["todo"].ty, "todo_list");
}

#[test]
fn checked_alone_changes_only_the_box() {
    let doc = sample_doc();
    let before = decoded(&doc);
    let change = set_block_text(&doc, "todo", None, Some(true)).unwrap();
    assert_eq!(change.text_id, None);
    let after = decoded(&doc);
    let mut expected = before.clone();
    expected.blocks.get_mut("todo").unwrap().data = json!({"checked": true, "align": "left"});
    assert_eq!(after, expected);
    set_block_text(&doc, "todo", None, Some(false)).unwrap();
    assert_eq!(decoded(&doc), before);
}

#[test]
fn empty_text_clears_the_text_and_keeps_the_block() {
    let doc = sample_doc();
    set_block_text(&doc, "para", Some(""), None).unwrap();
    let after = decoded(&doc);
    assert!(after.text_map["t-para"].is_empty());
    assert_eq!(after.blocks["para"].ty, "paragraph");
}

#[test]
fn a_code_block_takes_several_lines_and_keeps_them_raw() {
    let doc = sample_doc();
    set_block_text(
        &doc,
        "code",
        Some("fn main() {\n    let **b** = 2;\n}"),
        None,
    )
    .unwrap();
    let after = decoded(&doc);
    assert_eq!(
        after.text_map["t-code"],
        vec![DeltaOp::plain("fn main() {\n    let **b** = 2;\n}")]
    );
    assert_eq!(after.blocks["code"].data, json!({"language": "rust"}));
}

#[test]
fn a_text_block_without_a_text_entry_gets_one_under_its_own_id() {
    let doc = sample_doc();
    let change = set_block_text(&doc, "bare", Some("Now with `text`"), None).unwrap();
    assert_eq!(change.text_id.as_deref(), Some("bare"));
    assert_eq!(field(&doc, "bare", "external_id").as_deref(), Some("bare"));
    assert_eq!(
        field(&doc, "bare", "external_type").as_deref(),
        Some("text")
    );
    assert_eq!(
        decoded(&doc).text_map["bare"],
        vec![
            DeltaOp::plain("Now with "),
            DeltaOp::with_attributes("text", attrs(&[("code", json!(true))])),
        ]
    );
}

#[test]
fn old_formatting_does_not_leak_into_the_new_text() {
    let doc = sample_doc();
    {
        let root = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(document)) = root.get(&txn, "document") else {
            panic!("document")
        };
        let Some(Out::YMap(meta)) = document.get(&txn, "meta") else {
            panic!("meta")
        };
        let Some(Out::YMap(texts)) = meta.get(&txn, "text_map") else {
            panic!("text_map")
        };
        let Some(Out::YText(text)) = texts.get(&txn, "t-para") else {
            panic!("text")
        };
        let bold = Attrs::from([(Arc::from("bold"), Any::Bool(true))]);
        text.format(&mut txn, 0, 5, bold);
    }
    assert_eq!(
        decoded(&doc).text_map["t-para"],
        vec![DeltaOp::with_attributes(
            "First",
            attrs(&[("bold", json!(true))])
        )]
    );
    set_block_text(&doc, "para", Some("Plain again"), None).unwrap();
    assert_eq!(
        decoded(&doc).text_map["t-para"],
        vec![DeltaOp::plain("Plain again")]
    );
}

#[test]
fn a_block_without_text_is_refused_and_the_message_says_so() {
    let doc = sample_doc();
    let message = refused(&doc, "pic", Some("caption"), None);
    assert!(
        message.contains("image block; it has no text to change"),
        "{message}"
    );
    assert!(
        message.contains("`appf doc rm-block <PATH> pic`, then `appf doc add <PATH> <KIND>`"),
        "{message}"
    );
    let message = refused(&doc, "page", Some("title"), None);
    assert!(
        message.contains("page block; it has no text to change"),
        "{message}"
    );
    assert!(
        message.contains("`appf page rename <PATH> <NEW_NAME>`"),
        "{message}"
    );
    assert!(message.contains("`appf db row set`"), "{message}");
}

#[test]
fn the_next_step_for_a_block_without_text_depends_on_its_type() {
    let doc = sample_doc();
    for (ty, want) in [
        (
            "simple_table",
            "take the id of one from `appf doc blocks <PATH> --all`",
        ),
        (
            "simple_table_cell",
            "take the id of one from `appf doc blocks <PATH> --all`",
        ),
        (
            "simple_columns",
            "take the id of one from `appf doc blocks <PATH> --all`",
        ),
        (
            "sub_page",
            "To rename the page it shows, use `appf page rename <PATH> <NEW_NAME>`",
        ),
        (
            "linked_page",
            "To rename the page it shows, use `appf page rename <PATH> <NEW_NAME>`",
        ),
        (
            "grid",
            "To rename the database it shows, do it in the AppFlowy app.",
        ),
        (
            "gallery",
            "To rename the database it shows, do it in the AppFlowy app.",
        ),
        (
            "timeline",
            "To rename the database it shows, do it in the AppFlowy app.",
        ),
        ("divider", "`appf doc rm-block <PATH> pic`"),
        ("audio", "`appf doc rm-block <PATH> pic`"),
        ("pdf", "`appf doc rm-block <PATH> pic`"),
    ] {
        let block = block_ref(&doc, "pic");
        block.insert(&mut doc.transact_mut(), "ty", ty);
        let message = refused(&doc, "pic", Some("x"), None);
        assert!(message.contains(want), "{ty}: {message}");
        assert!(message.ends_with("Nothing was changed."), "{ty}: {message}");
    }
}

#[test]
fn a_block_appf_cannot_make_is_not_suggested_for_removal() {
    let doc = sample_doc();
    for ty in ["ai_meeting", "google_drive", "a_later_kind"] {
        let block = block_ref(&doc, "pic");
        block.insert(&mut doc.transact_mut(), "ty", ty);
        let message = refused(&doc, "pic", Some("x"), None);
        assert!(
            message.contains("Change it in the AppFlowy app."),
            "{ty}: {message}"
        );
        assert!(!message.contains("rm-block"), "{ty}: {message}");
    }
}

#[test]
fn a_block_id_that_starts_with_a_hyphen_is_suggested_after_two_hyphens() {
    let doc = sample_doc();
    {
        let root = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(document)) = root.get(&txn, "document") else {
            panic!("document")
        };
        let Some(Out::YMap(blocks)) = document.get(&txn, "blocks") else {
            panic!("blocks")
        };
        blocks.insert(&mut txn, "-pic", block("-pic", "image", "page", "{}", None));
    }
    let message = set_block_text(&doc, "-pic", Some("x"), None)
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("`appf doc rm-block <PATH> -- -pic`"),
        "{message}"
    );
}

#[test]
fn br_makes_a_line_break_inside_one_block() {
    let doc = sample_doc();
    set_block_text(&doc, "para", Some("one<br>two"), None).unwrap();
    assert_eq!(
        decoded(&doc).text_map["t-para"],
        vec![DeltaOp::plain("one\ntwo")]
    );
}

#[test]
fn an_unknown_block_id_is_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "nope", Some("x"), None);
    assert!(
        message.contains("Block nope is not in this document"),
        "{message}"
    );
    assert!(message.contains("appf doc blocks --all"), "{message}");
}

#[test]
fn several_lines_are_refused_outside_a_code_block() {
    let doc = sample_doc();
    let message = refused(&doc, "para", Some("one\ntwo"), None);
    assert!(message.contains("more than one line"), "{message}");
    assert!(message.contains("Write <br> for a line break"), "{message}");
    assert!(message.contains("`appf doc append <PATH>`"), "{message}");
}

#[test]
fn checked_is_refused_on_a_block_that_is_not_a_to_do() {
    let doc = sample_doc();
    let message = refused(&doc, "para", Some("x"), Some(true));
    assert!(
        message.contains("--checked is for a to-do block"),
        "{message}"
    );
}

#[test]
fn neither_text_nor_checked_is_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "para", None, None);
    assert!(
        message.contains("Give the new text, or --checked"),
        "{message}"
    );
}

#[test]
fn checked_does_not_overwrite_data_that_is_not_a_json_object() {
    let doc = sample_doc();
    {
        let block = block_ref(&doc, "todo");
        let mut txn = doc.transact_mut();
        block.insert(&mut txn, "data", "[1,2]");
    }
    let message = refused(&doc, "todo", None, Some(true));
    assert!(message.contains("is not a JSON object"), "{message}");
}

#[test]
fn checked_does_not_overwrite_data_that_holds_a_shared_value() {
    let doc = sample_doc();
    {
        let block = block_ref(&doc, "todo");
        let mut txn = doc.transact_mut();
        block.insert(
            &mut txn,
            "data",
            MapPrelim::from_iter(vec![("checked", In::from(false))]),
        );
    }
    let before = full_state(&doc);
    assert!(set_block_text(&doc, "todo", None, Some(true)).is_err());
    assert_eq!(full_state(&doc), before);
}

#[tokio::test]
async fn set_text_pushes_one_update_that_changes_only_that_block() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let out = modify::set_text(&ctx, DOC, "todo", Some("Ship **it**"), Some(true), false)
        .await
        .unwrap();
    assert_eq!(out["view_id"], DOC);
    assert_eq!(out["block_id"], "todo");
    assert_eq!(out["type"], "todo_list");
    assert_eq!(out["text_changed"], true);
    assert_eq!(out["checked"], true);
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    let after = decoded(&apply_pushed(&original, &bodies[0]));
    let mut expected = decoded(&original);
    expected.blocks.get_mut("todo").unwrap().data = json!({"checked": true, "align": "left"});
    expected.text_map.insert(
        "t-todo".into(),
        vec![
            DeltaOp::plain("Ship "),
            DeltaOp::with_attributes("it", attrs(&[("bold", json!(true))])),
        ],
    );
    assert_eq!(after, expected);
}

#[tokio::test]
async fn a_refused_set_text_sends_no_update() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let err = modify::set_text(&ctx, DOC, "pic", Some("x"), None, false)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("it has no text to change"),
        "{err}"
    );
    assert!(bodies.lock().unwrap().is_empty());
}

const READ_AS_JSON: &str =
    "To read it, try `appf doc get 22222222-2222-2222-2222-222222222222 --format json`";
const SPLIT: &str = "Split the page into smaller pages in the AppFlowy app.";

#[tokio::test]
async fn a_document_appf_will_not_decode_can_still_be_read_as_json() {
    let server = MockServer::start_async().await;
    let doc = sample_doc();
    let mut value = Any::Null;
    for _ in 0..200 {
        value = Any::Array(Arc::from(vec![value]));
    }
    let root = doc.get_or_insert_map("data");
    root.insert(&mut doc.transact_mut(), "deep", value);
    mock_collab_get(&server, &doc).await;
    let ctx = ctx_for(&server).await;
    let message = ops::blocks(&ctx, DOC).await.unwrap_err().to_string();
    assert!(
        message.contains("Open and edit it in the AppFlowy app."),
        "{message}"
    );
    assert!(message.contains(READ_AS_JSON), "{message}");
}

#[tokio::test]
async fn an_answer_too_large_to_read_says_to_split_the_page() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}"));
            then.status(200).body(vec![b' '; 64 * 1024 * 1024 + 1]);
        })
        .await;
    let ctx = ctx_for(&server).await;
    let message = ops::blocks(&ctx, DOC).await.unwrap_err().to_string();
    assert!(
        message.contains("more than 64 MB in one answer"),
        "{message}"
    );
    assert!(message.contains(SPLIT), "{message}");
    assert!(message.contains(READ_AS_JSON), "{message}");
    let message = modify::set_text(&ctx, DOC, "para", Some("x"), None, false)
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains(SPLIT), "{message}");
    assert!(!message.contains("--format json"), "{message}");
}

#[tokio::test]
async fn a_collab_that_is_no_document_gets_no_advice_to_read_it_as_json() {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &Doc::new()).await;
    let ctx = ctx_for(&server).await;
    let message = ops::blocks(&ctx, DOC).await.unwrap_err().to_string();
    assert!(!message.contains("--format json"), "{message}");
}

fn with_inline_object(attributes: Attrs) -> Doc {
    let doc = sample_doc();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let Some(Out::YMap(document)) = root.get(&txn, "document") else {
        panic!("document")
    };
    let Some(Out::YMap(meta)) = document.get(&txn, "meta") else {
        panic!("meta")
    };
    let Some(Out::YMap(texts)) = meta.get(&txn, "text_map") else {
        panic!("texts")
    };
    let Some(Out::YText(text)) = texts.get(&txn, "t-para") else {
        panic!("text")
    };
    text.insert_with_attributes(&mut txn, 0, "$", attributes);
    drop(txn);
    doc
}

fn date_mention() -> Attrs {
    let mention = std::collections::HashMap::from([
        ("type".to_string(), Any::from("date")),
        ("date".to_string(), Any::from("2026-01-02T00:00:00Z")),
    ]);
    Attrs::from([("mention".into(), Any::from(mention))])
}

#[tokio::test]
async fn new_text_that_drops_a_mention_or_a_formula_is_written_only_when_asked() {
    for (attributes, held) in [
        (date_mention(), "1 date mention"),
        (
            Attrs::from([("formula".into(), Any::from("x^2"))]),
            "1 formula in text",
        ),
    ] {
        let doc = with_inline_object(attributes);
        let server = MockServer::start_async().await;
        mock_collab_get(&server, &doc).await;
        let pushes = mock_web_update(&server).await;
        let ctx = ctx_for(&server).await;
        let message = modify::set_text(&ctx, DOC, "para", Some("New"), None, false)
            .await
            .unwrap_err()
            .to_string();
        assert!(message.contains(&format!("drops {held}")), "{message}");
        assert!(message.contains("--replace-all"), "{message}");
        assert!(message.ends_with("Nothing was changed."), "{message}");
        assert!(pushes.lock().unwrap().is_empty());

        modify::set_text(&ctx, DOC, "para", Some("New"), None, true)
            .await
            .unwrap();
        let pushed = pushes.lock().unwrap()[0].clone();
        assert_eq!(
            decoded(&apply_pushed(&doc, &pushed)).text_map["t-para"],
            vec![DeltaOp::plain("New")]
        );
    }
}

#[tokio::test]
async fn a_block_with_comments_on_its_text_is_written_only_when_asked() {
    let marks = Any::Array(vec![Any::from("c-1"), Any::from("c-2")].into());
    let doc = with_inline_object(Attrs::from([("comment-ids".into(), marks)]));
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &doc).await;
    let pushes = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let message = modify::set_text(&ctx, DOC, "para", Some("New"), None, false)
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains("has 2 comments on it"), "{message}");
    assert!(message.contains("--replace-all"), "{message}");
    assert!(message.ends_with("Nothing was changed."), "{message}");
    assert!(pushes.lock().unwrap().is_empty());

    modify::set_text(&ctx, DOC, "para", Some("New"), None, true)
        .await
        .unwrap();
    let pushed = pushes.lock().unwrap()[0].clone();
    assert_eq!(
        decoded(&apply_pushed(&doc, &pushed)).text_map["t-para"],
        vec![DeltaOp::plain("New")]
    );
}

fn mention_of(op: &DeltaOp) -> Value {
    op.attributes
        .as_ref()
        .and_then(|attributes| attributes.get("mention"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn reminder_mention() -> Attrs {
    let mention = std::collections::HashMap::from([
        ("type".to_string(), Any::from("date")),
        ("date".to_string(), Any::from("2026-12-24T09:00:00.000")),
        ("include_time".to_string(), Any::from(true)),
        ("reminder_id".to_string(), Any::from("r-1")),
        ("reminder_option".to_string(), Any::from("oneHourBefore")),
    ]);
    Attrs::from([("mention".into(), Any::from(mention))])
}

#[tokio::test]
async fn new_text_that_writes_the_mention_again_keeps_it() {
    let doc = with_inline_object(date_mention());
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &doc).await;
    let pushes = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    modify::set_text(
        &ctx,
        DOC,
        "para",
        Some("Due @[2 Jan](date:2026-01-02) or $x^2$ first"),
        None,
        false,
    )
    .await
    .unwrap();
    let pushed = pushes.lock().unwrap()[0].clone();
    let text = decoded(&apply_pushed(&doc, &pushed)).text_map["t-para"].clone();
    assert_eq!(text[0], DeltaOp::plain("Due "));
    assert_eq!(text[1].insert, "@");
    assert_eq!(
        mention_of(&text[1]),
        json!({"type": "date", "date": "2026-01-02T00:00:00.000", "include_time": false})
    );
    assert_eq!(text[3].insert, "$");
    assert_eq!(text[4], DeltaOp::plain(" first"));
}

#[tokio::test]
async fn a_mention_set_text_cannot_write_is_kept_unless_asked() {
    let row_mention = std::collections::HashMap::from([
        ("type".to_string(), Any::from("page")),
        ("page_id".to_string(), Any::from("v-1")),
        ("block_id".to_string(), Any::from("r-1")),
        ("database_id".to_string(), Any::from("d-1")),
    ]);
    let doc = with_inline_object(Attrs::from([("mention".into(), Any::from(row_mention))]));
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &doc).await;
    let pushes = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let message = modify::set_text(&ctx, DOC, "para", Some("@[Row](v-1#r-1)"), None, false)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("holds 1 page mention, which set-text cannot write"),
        "{message}"
    );
    assert!(pushes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_reminder_keeps_its_id_and_a_dropped_one_is_set_to_none() {
    for (new, option) in [
        (
            "@[x](date:2026-12-24T09:00?reminder=atTimeOfEvent)",
            "atTimeOfEvent",
        ),
        ("@[x](date:2026-12-24T09:00)", "none"),
    ] {
        let doc = with_inline_object(reminder_mention());
        let server = MockServer::start_async().await;
        mock_collab_get(&server, &doc).await;
        let pushes = mock_web_update(&server).await;
        let ctx = ctx_for(&server).await;
        modify::set_text(&ctx, DOC, "para", Some(new), None, false)
            .await
            .unwrap();
        let pushed = pushes.lock().unwrap()[0].clone();
        let text = decoded(&apply_pushed(&doc, &pushed)).text_map["t-para"].clone();
        let mention = mention_of(&text[0]);
        assert_eq!(mention["reminder_id"], "r-1", "{new}");
        assert_eq!(mention["reminder_option"], option, "{new}");
    }
}

#[tokio::test]
async fn a_bad_date_is_refused_before_anything_is_written() {
    let doc = sample_doc();
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &doc).await;
    let pushes = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let message = modify::set_text(&ctx, DOC, "para", Some("@[x](date:2026-02-3)"), None, false)
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains("is not a date"), "{message}");
    assert!(pushes.lock().unwrap().is_empty());
}

const ME: &str = "a1111111-1111-4111-8111-111111111111";
const ADA: &str = "a2222222-2222-4222-8222-222222222222";

async fn mock_people(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/mentionable-person"));
            then.status(200).json_body(ok(json!({"persons": [
                {"person_id": ME, "name": "Me Example", "email": "me@example.com"},
                {"person_id": ADA, "name": "Ada Example", "email": "ada@example.com"},
                {"person_id": "a3333333-3333-4333-8333-333333333333", "name": "Twin", "email": "twin1@example.com"},
                {"person_id": "a4444444-4444-4444-8444-444444444444", "name": "Twin", "email": "twin2@example.com"}
            ]})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/user/profile");
            then.status(200)
                .json_body(ok(json!({"uuid": ME, "email": "me@example.com"})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(json!({
                "view_id": WS, "name": "Workspace", "children": [
                    {"view_id": DOC, "name": "Notes", "layout": 0, "children": []}
                ]
            })));
        })
        .await;
}

async fn mock_page_mention(server: &MockServer) -> Arc<std::sync::Mutex<Vec<Value>>> {
    let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
    let keep = bodies.clone();
    server
        .mock_async(move |when, then| {
            when.method(PUT)
                .path(format!("/api/workspace/{WS}/page-view/{DOC}/page-mention"))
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

async fn set_person_text(text: &str, notify: bool) -> (Result<Vec<DeltaOp>, String>, Vec<Value>) {
    let doc = sample_doc();
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &doc).await;
    mock_people(&server).await;
    let told = mock_page_mention(&server).await;
    let pushes = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let change = modify::NewText {
        text: Some(text),
        checked: None,
        replace_all: false,
        notify,
    };
    let done = modify::set_text_and_tell(&ctx, DOC, "para", &change).await;
    let told = told.lock().unwrap().clone();
    let written = done.map_err(|e| e.to_string()).map(|_| {
        let pushed = pushes.lock().unwrap()[0].clone();
        decoded(&apply_pushed(&doc, &pushed)).text_map["t-para"].clone()
    });
    (written, told)
}

#[tokio::test]
async fn a_person_is_found_by_email_name_or_id_and_stored_as_the_web_app_stores_it() {
    for who in ["ada@example.com", "Ada Example", ADA] {
        let (written, _) =
            set_person_text(&format!("Ask @[someone](person:{who}) now"), false).await;
        let written = written.unwrap();
        assert_eq!(written[1].insert, "@");
        assert_eq!(
            mention_of(&written[1]),
            json!({
                "type": "person", "person_id": ADA, "person_name": "Ada Example",
                "page_id": DOC, "block_id": "para"
            }),
            "{who}"
        );
    }
}

#[tokio::test]
async fn an_unknown_or_ambiguous_person_is_refused() {
    for (who, want) in [
        ("nobody@example.com", "No member of this workspace"),
        ("Twin", "More than one member"),
    ] {
        let (written, told) = set_person_text(&format!("@[x](person:{who})"), false).await;
        let message = written.unwrap_err();
        assert!(message.contains(want), "{message}");
        assert!(told.is_empty());
    }
}

#[tokio::test]
async fn mentioning_someone_else_tells_the_server_and_mentioning_yourself_does_not() {
    let (_, told) = set_person_text("@[me](person:me@example.com)", true).await;
    assert!(told.is_empty(), "{told:?}");
    let (_, told) = set_person_text("@[Ada](person:ada@example.com)", false).await;
    assert_eq!(
        told,
        vec![json!({
            "person_id": ADA, "block_id": "para",
            "require_notification": false, "view_name": "Notes", "view_layout": 0,
            "is_row_document": false
        })]
    );
    let (_, told) = set_person_text("@[Ada](person:ada@example.com)", true).await;
    assert_eq!(told[0]["require_notification"], true);
}

#[tokio::test]
async fn a_failure_to_tell_the_server_after_the_text_is_saved_is_a_warning() {
    let doc = sample_doc();
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &doc).await;
    mock_people(&server).await;
    server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/workspace/{WS}/page-view/{DOC}/page-mention"));
            then.status(400)
                .json_body(json!({"code": 1, "message": "refused"}));
        })
        .await;
    let pushes = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let change = modify::NewText {
        text: Some("Ask @[Ada](person:ada@example.com)"),
        checked: None,
        replace_all: false,
        notify: false,
    };
    let out = modify::set_text_and_tell(&ctx, DOC, "para", &change)
        .await
        .expect("the text is saved, so the command succeeds");
    assert_eq!(pushes.lock().unwrap().len(), 1);
    let warning = out["warning"].as_str().expect("a warning");
    assert!(warning.contains("The text is saved"), "{warning}");
    assert!(warning.contains("do not write it again"), "{warning}");
}
