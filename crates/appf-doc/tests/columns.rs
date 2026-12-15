use appf_core::collab::Document;
use appf_core::delta::DeltaOp;
use appf_core::{AppFlowyClient, Ctx};
use appf_doc::edit::dangling_ids;
use appf_doc::slash::{self, AddArgs, Kind};
use clap::Parser;
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, Transact};

mod common;
use common::*;

fn attrs(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().cloned().expect("an object")
}

fn texts(list: &[&str]) -> Vec<String> {
    list.iter().map(|text| text.to_string()).collect()
}

#[test]
fn each_text_becomes_the_paragraph_of_its_column() {
    let columns =
        slash::columns_with(2, &texts(&["Left **side**", "Right side"])).expect("columns");
    assert_eq!(
        (columns.ty.as_str(), &columns.data, &columns.text),
        ("simple_columns", &json!({}), &None)
    );
    assert_eq!(columns.children.len(), 2);
    for column in &columns.children {
        assert_eq!(
            (column.ty.as_str(), &column.data, &column.text),
            ("simple_column", &json!({"ratio": 0.5}), &None)
        );
        assert_eq!(column.children.len(), 1);
        assert_eq!(
            (column.children[0].ty.as_str(), &column.children[0].data),
            ("paragraph", &json!({}))
        );
    }
    assert_eq!(
        columns.children[0].children[0].text,
        Some(vec![
            DeltaOp::plain("Left "),
            DeltaOp::with_attributes("side", attrs(json!({"bold": true}))),
        ])
    );
    assert_eq!(
        columns.children[1].children[0].text,
        Some(vec![DeltaOp::plain("Right side")])
    );
}

#[test]
fn a_column_text_with_several_markdown_blocks_makes_several_blocks() {
    let columns =
        slash::columns_with(2, &texts(&["## Plan\n\n- one\n- two", "Done"])).expect("columns");
    let left: Vec<(&str, &Value)> = columns.children[0]
        .children
        .iter()
        .map(|block| (block.ty.as_str(), &block.data))
        .collect();
    assert_eq!(
        left,
        vec![
            ("heading", &json!({"level": 2})),
            ("bulleted_list", &json!({})),
            ("bulleted_list", &json!({})),
        ]
    );
    assert_eq!(
        columns.children[0].children[0].text,
        Some(vec![DeltaOp::plain("Plan")])
    );
    assert_eq!(
        columns.children[0].children[2].text,
        Some(vec![DeltaOp::plain("two")])
    );
}

#[test]
fn a_column_without_text_holds_one_empty_paragraph() {
    let columns = slash::columns_with(3, &texts(&["Only the first", ""])).expect("columns");
    assert_eq!(columns.children.len(), 3);
    for column in &columns.children[1..] {
        assert_eq!(column.data, json!({"ratio": 1.0 / 3.0}));
        assert_eq!(column.children.len(), 1);
        assert_eq!(column.children[0].ty, "paragraph");
        assert_eq!(column.children[0].text, Some(Vec::new()));
    }
    assert_eq!(
        slash::columns_with(4, &[]).expect("columns"),
        slash::columns_spec(4)
    );
}

#[derive(Debug, Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: appf_doc::Cmd,
}

fn parse(args: &[&str]) -> AddArgs {
    let mut line = vec!["appf", "doc", "add"];
    line.extend_from_slice(args);
    match Cli::try_parse_from(line).expect("a command line").cmd {
        appf_doc::Cmd::Doc(appf_doc::DocCmd::Add(args)) => *args,
        other => panic!("not doc add: {other:?}"),
    }
}

#[test]
fn the_command_line_reads_count_and_one_text_per_column() {
    let a = parse(&["P", "columns", "--count", "3"]);
    assert_eq!((a.kind, a.cols), (Kind::Columns, Some(3)));
    a.validate().expect("--count 3");
    assert_eq!(parse(&["P", "columns", "--cols", "4"]).cols, Some(4));
    let a = parse(&["P", "columns", "--text", "Left", "--text", "Right"]);
    assert_eq!(a.column_text, texts(&["Left", "Right"]));
    assert_eq!(a.text, None);
    a.validate().expect("two texts");
    parse(&["P", "columns"]).validate().expect("the default");
}

#[test]
fn wrong_column_arguments_are_refused_with_what_to_do() {
    let mut cases: Vec<(AddArgs, &str)> = Vec::new();
    let mut a = AddArgs::new(DOC, Kind::Columns);
    a.cols = Some(1);
    cases.push((a, "`columns` takes --count 2, 3 or 4"));
    let mut a = AddArgs::new(DOC, Kind::Columns);
    a.cols = Some(1);
    cases.push((a, "For a single column, use `appf doc add <PATH> text`."));
    let mut a = AddArgs::new(DOC, Kind::Columns);
    a.column_text = texts(&["a", "b", "c", "d", "e"]);
    cases.push((a, "use `appf doc add <PATH> table --rows 1 --cols N`."));
    let mut a = AddArgs::new(DOC, Kind::Columns);
    a.cols = Some(2);
    a.column_text = texts(&["a", "b", "c"]);
    cases.push((a, "There are 3 --text for 2 columns"));
    let mut a = AddArgs::new(DOC, Kind::Columns);
    a.text = Some("words".into());
    cases.push((
        a,
        "TEXT does not go with `columns`. It takes: --cols, --text.",
    ));
    let mut a = AddArgs::new(DOC, Kind::Heading1);
    a.column_text = texts(&["a"]);
    cases.push((a, "--text does not go with `heading1`"));
    for (args, want) in cases {
        let err = args.validate().expect_err(want).to_string();
        assert!(err.contains(want), "{err}");
    }
}

fn empty_doc() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let cm = meta.insert(&mut txn, "children_map", empty_map());
    meta.insert(&mut txn, "text_map", empty_map());
    let page = MapPrelim::from_iter(vec![
        ("id", In::from("page")),
        ("ty", In::from("page")),
        ("parent", In::from("")),
        ("children", In::from("page")),
        ("data", In::from("{}")),
        ("external_id", In::Any(Any::Null)),
        ("external_type", In::Any(Any::Null)),
    ]);
    blocks.insert(&mut txn, "page", page);
    cm.insert(&mut txn, "page", ArrayPrelim::from(Vec::<In>::new()));
    drop(txn);
    doc
}

async fn add_on(server: &MockServer, args: &AddArgs) -> (Value, Document, usize) {
    let original = empty_doc();
    mock_collab_get(server, &original).await;
    let bodies = mock_web_update(server).await;
    let ctx = ctx_for(server).await;
    let out = slash::add(&ctx, args).await.expect("doc add");
    let bodies = bodies.lock().unwrap().clone();
    let after = apply_pushed(&original, bodies.last().expect("a web-update"));
    (out, decoded(&after), bodies.len())
}

#[tokio::test]
async fn doc_add_columns_with_text_pushes_one_update_with_a_paragraph_per_column() {
    let server = MockServer::start_async().await;
    let mut a = AddArgs::new(DOC, Kind::Columns);
    a.column_text = texts(&["Left **side**", "Middle", "Right"]);
    let (out, d, pushes) = add_on(&server, &a).await;
    assert_eq!(pushes, 1);
    assert_eq!(out["type"], "simple_columns");
    let id = out["block_id"].as_str().unwrap();
    assert_eq!(d.children_map["page"], vec![id.to_string()]);
    assert_eq!(d.blocks[id].data, json!({}));
    assert_eq!(d.blocks[id].external_id, None);
    let columns = &d.children_map[id];
    assert_eq!(columns.len(), 3);
    let mut seen = Vec::new();
    for column in columns {
        assert_eq!(d.blocks[column].ty, "simple_column");
        assert_eq!(d.blocks[column].data, json!({"ratio": 1.0 / 3.0}));
        assert_eq!(d.blocks[column].external_id, None);
        let inside = &d.children_map[column];
        assert_eq!(inside.len(), 1);
        assert_eq!(d.blocks[&inside[0]].ty, "paragraph");
        assert_eq!(
            d.blocks[&inside[0]].external_id.as_deref(),
            Some(inside[0].as_str())
        );
        seen.push(d.text_map[&inside[0]].clone());
    }
    assert_eq!(
        seen,
        vec![
            vec![
                DeltaOp::plain("Left "),
                DeltaOp::with_attributes("side", attrs(json!({"bold": true})))
            ],
            vec![DeltaOp::plain("Middle")],
            vec![DeltaOp::plain("Right")],
        ]
    );
    assert!(dangling_ids(&d).is_empty());
}

#[tokio::test]
async fn doc_add_columns_without_text_pushes_two_columns_with_an_empty_paragraph_each() {
    let server = MockServer::start_async().await;
    let (out, d, _) = add_on(&server, &AddArgs::new(DOC, Kind::Columns)).await;
    let id = out["block_id"].as_str().unwrap();
    let columns = &d.children_map[id];
    assert_eq!(columns.len(), 2);
    for column in columns {
        assert_eq!(d.blocks[column].data, json!({"ratio": 0.5}));
        let inside = &d.children_map[column];
        assert_eq!(inside.len(), 1);
        assert_eq!(d.text_map[&inside[0]], Vec::<DeltaOp>::new());
    }
}

#[tokio::test]
async fn too_many_texts_send_no_request() {
    let server = MockServer::start_async().await;
    let any = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(500);
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    let ctx = Ctx::for_test(client, true, Some(WS.into()));
    let mut a = AddArgs::new(DOC, Kind::Columns);
    a.cols = Some(2);
    a.column_text = texts(&["a", "b", "c"]);
    assert!(slash::add(&ctx, &a).await.is_err());
    assert_eq!(any.calls_async().await, 0);
}
