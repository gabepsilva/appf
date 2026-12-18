use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use appf_core::collab::Document;
use appf_core::delta::DeltaOp;
use appf_doc::edit::{all_blocks, dangling_ids};
use appf_doc::modify::{
    self, move_block, plan_move, put_back, take_out, untangle, untangle_move, MovePlan, Moved,
    Place, Planned,
};
use httpmock::prelude::*;
use serde_json::{json, Map as JsonMap, Value};
use yrs::types::map::MapEvent;
use yrs::types::text::TextPrelim;
use yrs::types::Attrs;
use yrs::types::EntryChange;
use yrs::updates::decoder::Decode;
use yrs::{
    Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, MapRef, Observable, Out, ReadTxn,
    StateVector, Text, Transact, Update,
};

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

const SAMPLE: [(&str, &str, &str, &str, Option<&str>); 13] = [
    ("head", "heading", "page", r#"{"level":2}"#, Some("Title")),
    ("p1", "paragraph", "page", "{}", Some("First")),
    ("p2", "paragraph", "page", "{}", Some("Second")),
    (
        "todo",
        "todo_list",
        "page",
        r#"{"checked":true}"#,
        Some("Task"),
    ),
    ("fruit", "bulleted_list", "page", "{}", Some("Fruit")),
    ("apple", "bulleted_list", "fruit", "{}", Some("Apple")),
    ("seed", "bulleted_list", "apple", "{}", Some("Seed")),
    ("pear", "bulleted_list", "fruit", "{}", Some("Pear")),
    ("veg", "bulleted_list", "page", "{}", Some("Vegetables")),
    ("carrot", "bulleted_list", "veg", "{}", Some("Carrot")),
    (
        "pic",
        "image",
        "page",
        r#"{"url":"https://example.com/a.png"}"#,
        None,
    ),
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

fn document_part(doc: &Doc, key: &str) -> MapRef {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let Some(Out::YMap(document)) = root.get(&txn, "document") else {
        panic!("document")
    };
    let Some(Out::YMap(part)) = document.get(&txn, key) else {
        panic!("{key}")
    };
    part
}

fn field(doc: &Doc, id: &str, key: &str) -> Option<String> {
    let blocks = document_part(doc, "blocks");
    let txn = doc.transact();
    let Some(Out::YMap(block)) = blocks.get(&txn, id) else {
        panic!("block {id}")
    };
    match block.get(&txn, key) {
        Some(Out::Any(Any::String(s))) => Some(s.to_string()),
        _ => None,
    }
}

fn kids(document: &Document, id: &str) -> Vec<String> {
    document.children_map[document.blocks[id].children.as_str()].clone()
}

fn text_of(document: &Document, id: &str) -> Vec<DeltaOp> {
    let key = document.blocks[id]
        .external_id
        .as_deref()
        .expect("a text id");
    document.text_map[key].clone()
}

fn assert_whole(doc: &Doc, document: &Document) {
    assert!(dangling_ids(document).is_empty());
    let listed = all_blocks(document);
    assert_eq!(
        listed.len() + 1,
        document.blocks.len(),
        "every block is in the tree once"
    );
    assert_eq!(
        document.children_map.len(),
        document.blocks.len(),
        "no child list is left over"
    );
    for row in &listed {
        assert_eq!(
            field(doc, &row.id, "parent").as_deref(),
            Some(row.parent.as_str())
        );
        assert_eq!(field(doc, &row.id, "id").as_deref(), Some(row.id.as_str()));
    }
    for key in document.text_map.keys() {
        let used = document
            .blocks
            .values()
            .any(|b| b.external_id.as_deref() == Some(key.as_str()));
        assert!(used, "text {key} belongs to no block");
    }
}

fn refused(doc: &Doc, id: &str, place: Place) -> String {
    let before = full_state(doc);
    let message = move_block(doc, id, &place).unwrap_err().to_string();
    assert_eq!(
        full_state(doc),
        before,
        "a refusal must leave the document as it was"
    );
    assert!(message.contains("Nothing was changed."), "{message}");
    message
}

fn same_ids(moved: &Moved, ids: &[&str]) {
    let expected: Vec<(String, String)> = ids
        .iter()
        .map(|id| (id.to_string(), id.to_string()))
        .collect();
    assert_eq!(moved.ids, expected);
}

#[test]
fn top_puts_the_block_first_on_the_page_and_it_keeps_its_id() {
    let doc = sample_doc();
    let before = decoded(&doc);
    let moved = move_block(&doc, "p2", &Place::Top).unwrap();
    assert!(moved.changed);
    assert_eq!((moved.parent.as_str(), moved.index), ("page", 0));
    assert_eq!(moved.block_id, "p2");
    same_ids(&moved, &["p2"]);
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(
        kids(&after, "page"),
        ["p2", "head", "p1", "todo", "fruit", "veg", "pic", "cols"]
    );
    assert_eq!(after.blocks["p2"], before.blocks["p2"]);
    assert_eq!(field(&doc, "p2", "external_type").as_deref(), Some("text"));
    assert_eq!(text_of(&after, "p2"), vec![DeltaOp::plain("Second")]);
    for (id, entry) in &before.blocks {
        assert_eq!(&after.blocks[id], entry, "block {id} must not change");
    }
    assert_eq!(after.text_map, before.text_map);
}

#[test]
fn bottom_moves_a_block_with_everything_inside_it_and_every_id_stays() {
    let doc = sample_doc();
    let moved = move_block(&doc, "fruit", &Place::Bottom).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("page", 7));
    same_ids(&moved, &["fruit", "apple", "seed", "pear"]);
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(
        kids(&after, "page"),
        ["head", "p1", "p2", "todo", "veg", "pic", "cols", "fruit"]
    );
    assert_eq!(kids(&after, "fruit"), ["apple", "pear"]);
    assert_eq!(kids(&after, "apple"), ["seed"]);
    assert_eq!(text_of(&after, "fruit"), vec![DeltaOp::plain("Fruit")]);
    assert_eq!(text_of(&after, "seed"), vec![DeltaOp::plain("Seed")]);
    assert_eq!(field(&doc, "seed", "parent").as_deref(), Some("apple"));
    assert_eq!(field(&doc, "fruit", "parent").as_deref(), Some("page"));
}

#[test]
fn into_makes_the_block_the_last_child_of_the_target() {
    let doc = sample_doc();
    let moved = move_block(&doc, "pear", &Place::Into("veg".into())).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("veg", 1));
    assert_eq!(moved.block_id, "pear");
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(kids(&after, "veg"), ["carrot", "pear"]);
    assert_eq!(kids(&after, "fruit"), ["apple"]);
    assert_eq!(field(&doc, "pear", "parent").as_deref(), Some("veg"));
    assert_eq!(text_of(&after, "pear"), vec![DeltaOp::plain("Pear")]);
}

#[test]
fn before_and_after_place_the_block_beside_the_named_block() {
    let doc = sample_doc();
    let moved = move_block(&doc, "todo", &Place::Before("p1".into())).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("page", 1));
    let after = decoded(&doc);
    assert_eq!(after.blocks["todo"].data, json!({"checked": true}));
    assert_eq!(after.blocks["todo"].ty, "todo_list");
    assert_eq!(kids(&after, "page")[..4], ["head", "todo", "p1", "p2"]);

    let moved = move_block(&doc, "head", &Place::After("p2".into())).unwrap();
    assert_eq!(
        (moved.parent.as_str(), moved.index),
        ("page", 3),
        "the index counts the block as gone from its old place"
    );
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(kids(&after, "page")[..4], ["todo", "p1", "p2", "head"]);
    assert_eq!(after.blocks["head"].data, json!({"level": 2}));

    let moved = move_block(&doc, "p1", &Place::After("carrot".into())).unwrap();
    assert_eq!((moved.parent.as_str(), moved.index), ("veg", 1));
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(kids(&after, "veg"), ["carrot", "p1"]);
}

#[test]
fn a_block_without_text_moves_and_gets_no_text_entry() {
    let doc = sample_doc();
    let texts = decoded(&doc).text_map.len();
    let moved = move_block(&doc, "pic", &Place::Top).unwrap();
    assert_eq!(moved.block_id, "pic");
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    let pic = &after.blocks["pic"];
    assert_eq!(pic.ty, "image");
    assert_eq!(pic.external_id, None);
    assert_eq!(pic.data, json!({"url": "https://example.com/a.png"}));
    assert_eq!(after.text_map.len(), texts);
}

#[test]
fn formatting_comments_references_and_fields_appf_does_not_know_stay_as_they_were() {
    let doc = sample_doc();
    {
        let blocks = document_part(&doc, "blocks");
        let texts = {
            let meta = document_part(&doc, "meta");
            let txn = doc.transact();
            let Some(Out::YMap(texts)) = meta.get(&txn, "text_map") else {
                panic!("text_map")
            };
            texts
        };
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(block)) = blocks.get(&txn, "p1") else {
            panic!("p1")
        };
        block.insert(&mut txn, "last_modified", 1_700_000_000_i64);
        let Some(Out::YText(text)) = texts.get(&txn, "t-p1") else {
            panic!("text")
        };
        text.format(
            &mut txn,
            0,
            3,
            Attrs::from([(Arc::from("bold"), Any::Bool(true))]),
        );
        text.format(
            &mut txn,
            3,
            2,
            Attrs::from([(Arc::from("comment-ids"), Any::from(r#"["c-1"]"#))]),
        );
        let reference = Attrs::from([(
            Arc::from("reference"),
            Any::from(r#"{"blockIds":["p1","head"],"number":1}"#),
        )]);
        text.insert_with_attributes(&mut txn, 5, "[1]", reference);
    }
    let before = decoded(&doc);
    let moved = move_block(&doc, "p1", &Place::Bottom).unwrap();
    assert_eq!(moved.block_id, "p1");
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(text_of(&after, "p1"), text_of(&before, "p1"));
    let bold: JsonMap<String, Value> = [("bold".to_string(), json!(true))].into_iter().collect();
    let text = text_of(&after, "p1");
    assert_eq!(text[0], DeltaOp::with_attributes("Fir", bold));
    assert_eq!(text[1].insert, "st");
    assert!(text[1]
        .attributes
        .as_ref()
        .is_some_and(|a| a.contains_key("comment-ids")));
    let reference = text[2]
        .attributes
        .as_ref()
        .and_then(|a| a.get("reference"))
        .and_then(Value::as_str);
    let reference: Value = serde_json::from_str(reference.expect("a reference")).unwrap();
    assert_eq!(reference, json!({"blockIds": ["p1", "head"], "number": 1}));
    let blocks = document_part(&doc, "blocks");
    let txn = doc.transact();
    let Some(Out::YMap(block)) = blocks.get(&txn, "p1") else {
        panic!("p1")
    };
    let stamp = block
        .get(&txn, "last_modified")
        .map(|value| value.to_string(&txn));
    assert_eq!(stamp.as_deref(), Some("1700000000"));
}

fn go(doc: &Doc, id: &str, place: Place) -> MovePlan {
    match plan_move(doc, id, &place).unwrap() {
        Planned::Go(plan) => plan,
        Planned::AlreadyThere(_) => panic!("{id} is already there"),
    }
}

fn listed_in(doc: &Doc, id: &str) -> usize {
    let document = decoded(doc);
    document
        .children_map
        .values()
        .map(|list| list.iter().filter(|kid| *kid == id).count())
        .sum()
}

fn update_since(doc: &Doc, since: &StateVector) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(since)
}

#[test]
fn between_the_two_steps_the_block_is_in_no_list_and_its_text_and_children_wait() {
    let doc = sample_doc();
    let plan = go(&doc, "fruit", Place::Into("veg".into()));
    take_out(&doc, &plan).unwrap();
    let half = decoded(&doc);
    for id in ["fruit", "apple", "seed", "pear"] {
        assert!(!half.blocks.contains_key(id), "{id} is out");
        assert_eq!(listed_in(&doc, id), usize::from(id != "fruit"));
    }
    assert!(half.text_map.contains_key("t-fruit"));
    assert_eq!(half.children_map["k-fruit"], ["apple", "pear"]);
    assert_eq!(
        kids(&half, "page"),
        ["head", "p1", "p2", "todo", "veg", "pic", "cols"]
    );
    put_back(&doc, &plan).unwrap();
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(kids(&after, "veg"), ["carrot", "fruit"]);
    assert_eq!(listed_in(&doc, "fruit"), 1);
}

#[test]
fn a_reader_sees_the_moved_blocks_go_and_come_back_so_the_web_app_redraws_them() {
    let doc = sample_doc();
    let reader = Doc::new();
    reader
        .transact_mut()
        .apply_update(Update::decode_v1(&full_state(&doc)).unwrap())
        .unwrap();
    let events: Arc<Mutex<Vec<(String, &'static str)>>> = Arc::default();
    let seen = events.clone();
    let blocks = document_part(&reader, "blocks");
    blocks.observe("reader", move |txn, event: &MapEvent| {
        for (key, change) in event.keys(txn) {
            let what = match change {
                EntryChange::Inserted(_) => "added",
                EntryChange::Removed(_) => "removed",
                EntryChange::Updated(_, _) => "updated",
            };
            seen.lock().unwrap().push((key.to_string(), what));
        }
    });
    let plan = go(&doc, "fruit", Place::Into("veg".into()));
    let start = doc.transact().state_vector();
    take_out(&doc, &plan).unwrap();
    let out = update_since(&doc, &start);
    let half = doc.transact().state_vector();
    put_back(&doc, &plan).unwrap();
    for update in [out, update_since(&doc, &half)] {
        reader
            .transact_mut()
            .apply_update(Update::decode_v1(&update).unwrap())
            .unwrap();
    }
    let mut got = events.lock().unwrap().clone();
    got.sort();
    let mut want: Vec<(String, &str)> = ["fruit", "apple", "seed", "pear"]
        .into_iter()
        .flat_map(|id| [(id.to_string(), "added"), (id.to_string(), "removed")])
        .collect();
    want.sort();
    assert_eq!(got, want);
    let after = decoded(&reader);
    assert_whole(&reader, &after);
    assert_eq!(kids(&after, "veg"), ["carrot", "fruit"]);
}

#[test]
fn two_moves_of_the_same_block_at_once_leave_it_in_one_list_after_untangle() {
    let doc = sample_doc();
    let other = Doc::new();
    other
        .transact_mut()
        .apply_update(Update::decode_v1(&full_state(&doc)).unwrap())
        .unwrap();
    let start = doc.transact().state_vector();
    move_block(&doc, "p1", &Place::Into("veg".into())).unwrap();
    move_block(&other, "p1", &Place::Bottom).unwrap();
    let mine = update_since(&doc, &start);
    let theirs = update_since(&other, &start);
    for (target, update) in [(&doc, &theirs), (&other, &mine)] {
        target
            .transact_mut()
            .apply_update(Update::decode_v1(update).unwrap())
            .unwrap();
    }
    assert_eq!(listed_in(&doc, "p1"), 2, "the race lists it twice");
    assert!(untangle(&doc, &["p1".to_string()]).unwrap());
    assert_eq!(listed_in(&doc, "p1"), 1);
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    let parent = field(&doc, "p1", "parent").unwrap();
    assert!(kids(&after, &parent).contains(&"p1".to_string()));
    assert!(!untangle(&doc, &["p1".to_string()]).unwrap());
}

#[test]
fn a_move_to_the_place_the_block_is_in_changes_nothing() {
    let doc = sample_doc();
    let before = full_state(&doc);
    for place in [Place::Top, Place::Before("p1".into())] {
        let moved = move_block(&doc, "head", &place).unwrap();
        assert!(!moved.changed);
        assert_eq!(
            (moved.block_id.as_str(), moved.parent.as_str(), moved.index),
            ("head", "page", 0)
        );
    }
    assert!(
        !move_block(&doc, "p1", &Place::After("head".into()))
            .unwrap()
            .changed
    );
    assert!(!move_block(&doc, "cols", &Place::Bottom).unwrap().changed);
    assert!(
        !move_block(&doc, "pear", &Place::Into("fruit".into()))
            .unwrap()
            .changed
    );
    assert_eq!(full_state(&doc), before);
}

#[test]
fn the_page_block_is_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "page", Place::Bottom);
    assert!(
        message.contains("is the page itself; it cannot be moved"),
        "{message}"
    );
    assert!(
        message.contains("`appf page move <PATH> <NEW_PARENT_PATH>`"),
        "{message}"
    );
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
        assert!(
            message.contains("cannot move into itself or into a block inside it"),
            "{message}"
        );
        assert!(
            message.contains("`appf doc blocks <PATH> --all`"),
            "{message}"
        );
    }
}

#[test]
fn before_or_after_itself_and_beside_the_page_are_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "p1", Place::Before("p1".into()));
    assert!(
        message.contains("cannot go before or after itself"),
        "{message}"
    );
    let message = refused(&doc, "p1", Place::After("page".into()));
    assert!(message.contains("Use --top or --bottom"), "{message}");
}

#[test]
fn unknown_ids_are_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "nope", Place::Top);
    assert!(
        message.contains("Block nope is not in this document"),
        "{message}"
    );
    let message = refused(&doc, "p1", Place::Into("nope".into()));
    assert!(
        message.contains("Block nope is not in this document"),
        "{message}"
    );
    let message = refused(&doc, "p1", Place::Before("nope".into()));
    assert!(
        message.contains("Block nope is not in this document"),
        "{message}"
    );
}

#[test]
fn a_target_that_holds_no_blocks_is_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "p1", Place::Into("head".into()));
    assert!(
        message.contains("is a heading block; blocks do not go inside it"),
        "{message}"
    );
    assert!(
        message.contains("Use `--before head` or `--after head` instead."),
        "{message}"
    );
    let message = refused(&doc, "p1", Place::Into("pic".into()));
    assert!(
        message.contains("is a image block; blocks do not go inside it"),
        "{message}"
    );
    let message = refused(&doc, "p1", Place::Before("col".into()));
    assert!(
        message.contains("sits inside a simple_columns block"),
        "{message}"
    );
    assert!(
        message.contains("Use `--before cols` or `--after cols` instead."),
        "{message}"
    );
}

#[test]
fn fixed_parts_and_the_only_block_of_a_column_are_refused() {
    let doc = sample_doc();
    let message = refused(&doc, "col", Place::Top);
    assert!(
        message.contains("a fixed part of a table or of columns"),
        "{message}"
    );
    assert!(
        message.contains("`appf doc move-block <PATH> cols`"),
        "{message}"
    );
    let message = refused(&doc, "only", Place::Top);
    assert!(
        message.contains("the only block of its column"),
        "{message}"
    );
    assert!(
        message.contains("`appf doc move-block <PATH> <OTHER_ID> --into col`"),
        "{message}"
    );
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
        let Some(Out::YMap(block)) = blocks.get(&txn, "seed") else {
            panic!("seed")
        };
        block.insert(
            &mut txn,
            "extra",
            MapPrelim::from_iter(vec![("k", In::from("v"))]),
        );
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
        .map(|r| {
            (
                r.depth,
                r.index,
                r.id.as_str(),
                r.ty.as_str(),
                r.parent.as_str(),
            )
        })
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

#[tokio::test]
async fn move_block_pushes_the_take_out_then_the_put_back_and_the_ids_stay() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let out = modify::move_to(&ctx, DOC, "apple", &Place::Into("veg".into()))
        .await
        .unwrap();
    assert_eq!(out["moved"], true);
    assert_eq!(out["old_block_id"], "apple");
    assert_eq!(out["block_id"], "apple");
    assert_eq!(out["parent"], "veg");
    assert_eq!(out["index"], 1);
    assert_eq!(out["ids"], json!({"apple": "apple", "seed": "seed"}));
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2, "one update takes it out, one puts it back");
    let half = apply_pushed(&original, &bodies[0]);
    let first = decoded(&half);
    assert!(!first.blocks.contains_key("apple") && !first.blocks.contains_key("seed"));
    assert_eq!(listed_in(&half, "apple"), 0);
    let pushed = apply_pushed(&half, &bodies[1]);
    let after = decoded(&pushed);
    assert_whole(&pushed, &after);
    assert_eq!(kids(&after, "veg"), ["carrot", "apple"]);
    assert_eq!(kids(&after, "apple"), ["seed"]);
    assert_eq!(kids(&after, "fruit"), ["pear"]);
    assert_eq!(text_of(&after, "seed"), vec![DeltaOp::plain("Seed")]);
}

#[tokio::test]
async fn a_refused_move_and_a_move_to_the_same_place_send_no_update() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let err = modify::move_to(&ctx, DOC, "fruit", &Place::Into("seed".into()))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("cannot move into itself"), "{err}");
    let out = modify::move_to(&ctx, DOC, "head", &Place::Top)
        .await
        .unwrap();
    assert_eq!(out["moved"], false);
    assert_eq!(out["block_id"], "head");
    assert!(bodies.lock().unwrap().is_empty());
}

#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Fine,
    FailsButKeeps,
    FailsAndDrops,
}

fn answer(body: Value) -> httpmock::HttpMockResponse {
    httpmock::HttpMockResponse::builder()
        .status(200)
        .header("content-type", "application/json")
        .body(body.to_string())
        .build()
}

fn made_up_failure() -> httpmock::HttpMockResponse {
    answer(json!({"code": 1, "message": "made-up connection failure"}))
}

struct PageServer {
    page: Arc<Mutex<Doc>>,
    writes: Arc<AtomicUsize>,
}

async fn page_server(
    server: &MockServer,
    page: Doc,
    writes: Vec<Answer>,
    good_reads: usize,
) -> PageServer {
    let page = Arc::new(Mutex::new(page));
    let reads = AtomicUsize::new(0);
    let shown = page.clone();
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}"))
                .query_param("collab_type", "0");
            then.respond_with(move |_| {
                if reads.fetch_add(1, Ordering::SeqCst) >= good_reads {
                    return made_up_failure();
                }
                let bytes = full_state(&shown.lock().unwrap());
                answer(ok(json!({"doc_state": bytes, "state_vector": []})))
            });
        })
        .await;
    let written = Arc::new(AtomicUsize::new(0));
    let (count, kept) = (written.clone(), page.clone());
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}/web-update"));
            then.respond_with(move |req| {
                let n = count.fetch_add(1, Ordering::SeqCst);
                let how = writes.get(n).copied().unwrap_or(Answer::Fine);
                if how != Answer::FailsAndDrops {
                    let body: Value = serde_json::from_slice(req.body().as_ref()).unwrap();
                    let bytes: Vec<u8> = body["doc_state"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|b| b.as_u64().unwrap() as u8)
                        .collect();
                    kept.lock()
                        .unwrap()
                        .transact_mut()
                        .apply_update(Update::decode_v1(&bytes).unwrap())
                        .unwrap();
                }
                match how {
                    Answer::Fine => answer(ok(Value::Null)),
                    _ => made_up_failure(),
                }
            });
        })
        .await;
    PageServer {
        page,
        writes: written,
    }
}

impl PageServer {
    fn now(&self) -> Doc {
        let copy = Doc::new();
        copy.transact_mut()
            .apply_update(Update::decode_v1(&full_state(&self.page.lock().unwrap())).unwrap())
            .unwrap();
        copy
    }
}

#[tokio::test]
async fn a_take_out_the_server_kept_although_appf_saw_an_error_is_put_back_at_the_new_place() {
    let server = MockServer::start_async().await;
    let page = page_server(&server, sample_doc(), vec![Answer::FailsButKeeps], 9).await;
    let ctx = ctx_for(&server).await;
    let out = modify::move_to(&ctx, DOC, "apple", &Place::Into("veg".into()))
        .await
        .unwrap();
    assert_eq!(out["moved"], true);
    let now = page.now();
    let after = decoded(&now);
    assert_whole(&now, &after);
    assert_eq!(kids(&after, "veg"), ["carrot", "apple"]);
    assert_eq!(kids(&after, "apple"), ["seed"]);
    assert_eq!(kids(&after, "fruit"), ["pear"]);
    assert_eq!(text_of(&after, "seed"), vec![DeltaOp::plain("Seed")]);
}

#[tokio::test]
async fn a_take_out_the_server_did_not_keep_gives_the_error_and_the_page_is_as_it_was() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    let before = decoded(&original);
    let page = page_server(&server, original, vec![Answer::FailsAndDrops], 9).await;
    let ctx = ctx_for(&server).await;
    let err = modify::move_to(&ctx, DOC, "apple", &Place::Into("veg".into()))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("made-up connection failure"), "{err}");
    assert!(!err.contains("missing from the page"), "{err}");
    assert_eq!(page.writes.load(Ordering::SeqCst), 1);
    let after = decoded(&page.now());
    assert_eq!(after.blocks.len(), before.blocks.len());
    assert_eq!(kids(&after, "fruit"), ["apple", "pear"]);
}

#[tokio::test]
async fn a_move_that_worked_succeeds_when_the_check_read_after_it_fails() {
    let server = MockServer::start_async().await;
    let page = page_server(&server, sample_doc(), vec![], 1).await;
    let ctx = ctx_for(&server).await;
    let out = modify::move_to(&ctx, DOC, "apple", &Place::Into("veg".into()))
        .await
        .unwrap();
    assert_eq!(out["moved"], true);
    assert_eq!(page.writes.load(Ordering::SeqCst), 2);
    assert_eq!(kids(&decoded(&page.now()), "veg"), ["carrot", "apple"]);
}

fn list_again(doc: &Doc, list: &str, at: u32, id: &str) {
    let meta = document_part(doc, "meta");
    let mut txn = doc.transact_mut();
    let Some(Out::YMap(children)) = meta.get(&txn, "children_map") else {
        panic!("children_map")
    };
    let Some(Out::YArray(kids)) = children.get(&txn, list) else {
        panic!("{list}")
    };
    kids.insert(&mut txn, at, id);
}

#[test]
fn a_block_put_twice_into_one_list_keeps_the_copy_at_the_place_it_was_moved_to() {
    let doc = sample_doc();
    let plan = go(&doc, "p1", Place::After("p2".into()));
    move_block(&doc, "p1", &Place::After("p2".into())).unwrap();
    list_again(&doc, "k-page", 0, "p1");
    assert_eq!(listed_in(&doc, "p1"), 2);
    assert!(untangle_move(&doc, &plan).unwrap());
    let after = decoded(&doc);
    assert_whole(&doc, &after);
    assert_eq!(
        kids(&after, "page"),
        ["head", "p2", "p1", "todo", "fruit", "veg", "pic", "cols"]
    );
    assert!(!untangle_move(&doc, &plan).unwrap());
}

#[tokio::test]
async fn a_failed_take_out_that_cannot_be_checked_gives_the_blocks_to_add_back() {
    let server = MockServer::start_async().await;
    page_server(&server, sample_doc(), vec![Answer::FailsButKeeps], 1).await;
    let ctx = ctx_for(&server).await;
    let err = modify::move_to(&ctx, DOC, "apple", &Place::Into("veg".into()))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("may have been taken out"), "{err}");
    assert!(err.contains("\"id\":\"seed\""), "{err}");
    assert!(err.contains("made-up connection failure"), "{err}");
}
