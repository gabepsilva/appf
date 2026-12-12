use std::sync::{Arc, Mutex};

use appf_core::collab::{decode_document, Document};
use appf_core::delta::DeltaOp;
use appf_core::{AppFlowyClient, Ctx};
use appf_doc::edit::{dangling_ids, top_level_blocks};
use appf_doc::slash::{self, AddArgs, BlockSpec, Kind};
use clap::Parser;
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::updates::decoder::Decode;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact, Update};

const WS: &str = "11111111-1111-1111-1111-111111111111";
const DOC: &str = "22222222-2222-2222-2222-222222222222";

const MENU: &str = "| Name | Price | Shop |\n| --- | --- | --- |\n| **Tea** | 2 | [site](https://example.com) |\n| Milk | 1 | corner |";

fn attrs(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().cloned().expect("an object")
}

fn cell_texts(table: &BlockSpec) -> Vec<Vec<Vec<DeltaOp>>> {
    table
        .children
        .iter()
        .map(|row| {
            row.children
                .iter()
                .map(|cell| cell.children[0].text.clone().expect("a paragraph with text"))
                .collect()
        })
        .collect()
}

#[test]
fn a_markdown_table_becomes_rows_of_cells_with_one_paragraph_each() {
    let table = slash::table_from_markdown(MENU).expect("a table");
    assert_eq!(table.ty, "simple_table");
    assert_eq!(table.data, json!({"enable_header_row": true}));
    assert_eq!(table.text, None);
    assert_eq!(table.children.len(), 3);
    for row in &table.children {
        assert_eq!((row.ty.as_str(), &row.data, &row.text), ("simple_table_row", &json!({}), &None));
        assert_eq!(row.children.len(), 3);
        for cell in &row.children {
            assert_eq!((cell.ty.as_str(), &cell.data, &cell.text), ("simple_table_cell", &json!({}), &None));
            assert_eq!(cell.children.len(), 1);
            assert_eq!((cell.children[0].ty.as_str(), &cell.children[0].data), ("paragraph", &json!({})));
            assert!(cell.children[0].children.is_empty());
        }
    }
}

#[test]
fn cells_keep_bold_text_and_links() {
    let table = slash::table_from_markdown(MENU).expect("a table");
    let texts = cell_texts(&table);
    assert_eq!(texts[0], vec![vec![DeltaOp::plain("Name")], vec![DeltaOp::plain("Price")], vec![DeltaOp::plain("Shop")]]);
    assert_eq!(texts[1][0], vec![DeltaOp::with_attributes("Tea", attrs(json!({"bold": true})))]);
    assert_eq!(
        texts[1][2],
        vec![DeltaOp::with_attributes("site", attrs(json!({"href": "https://example.com"})))]
    );
    assert_eq!(texts[2][2], vec![DeltaOp::plain("corner")]);
}

#[test]
fn a_short_row_is_filled_with_empty_cells_and_blank_lines_around_are_ignored() {
    let table = slash::table_from_markdown("\n\n| a | b | c |\n|---|---|---|\n| 1 |\n\n").expect("a table");
    let texts = cell_texts(&table);
    assert_eq!(texts.len(), 2);
    assert_eq!(texts[1], vec![vec![DeltaOp::plain("1")], Vec::new(), Vec::new()]);
}

#[test]
fn text_that_is_not_one_table_is_refused() {
    for text in ["", "just words", "| a | b |", "| a |\n|---|\n| 1 |\n\nand a line after", "# Title\n\n| a |\n|---|\n| 1 |"] {
        let err = slash::table_from_markdown(text).expect_err(text).to_string();
        assert!(err.contains("not one Markdown table"), "{text:?}: {err}");
    }
}

#[test]
fn a_table_past_the_size_limit_is_refused() {
    let mut long = String::from("| a |\n|---|\n");
    for n in 0..slash::TABLE_MAX_ROWS {
        long.push_str(&format!("| {n} |\n"));
    }
    let err = slash::table_from_markdown(&long).expect_err("too long").to_string();
    assert!(err.contains("up to 100 rows and 50 columns"), "{err}");
    assert!(err.contains("Split it into smaller tables"), "{err}");
    assert!(err.contains("`appf doc append <PATH>`"), "{err}");
    let wide = format!("|{}\n|{}\n", " x |".repeat(51), "---|".repeat(51));
    let err = slash::table_from_markdown(&wide).expect_err("too wide").to_string();
    assert!(err.contains("51 columns"), "{err}");
    let appended = appf_core::markdown::parse_markdown_to_blocks(&wide, None);
    assert_eq!(appended[0].ty, "simple_table");
    assert_eq!(appended[0].children[0].children.len(), 51, "append takes what `table` refuses");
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
        appf_doc::Cmd::Doc(appf_doc::DocCmd::Add(args)) => args,
        other => panic!("not doc add: {other:?}"),
    }
}

#[test]
fn the_command_line_takes_a_table_from_text_a_file_or_a_size() {
    let a = parse(&["P", "table", "-"]);
    assert_eq!((a.kind, a.text.as_deref()), (Kind::Table, Some("-")));
    a.validate().expect("standard input");
    let a = parse(&["P", "table", "--file", "prices.md"]);
    assert_eq!(a.file, vec![std::path::PathBuf::from("prices.md")]);
    a.validate().expect("a file");
    let a = parse(&["P", "table", "--rows", "2", "--cols", "4"]);
    assert_eq!((a.rows, a.cols), (Some(2), Some(4)));
    a.validate().expect("a size");
    parse(&["P", "table"]).validate().expect("the default size");
}

#[test]
fn a_table_given_twice_is_refused() {
    let mut cases: Vec<(AddArgs, &str)> = Vec::new();
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.text = Some(MENU.into());
    a.rows = Some(3);
    cases.push((a, "a Markdown table (TEXT, --file F, or `-` for standard input), or --rows and --cols"));
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.file = vec!["t.md".into()];
    a.cols = Some(3);
    cases.push((a, "or --rows and --cols for an empty one"));
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.text = Some(MENU.into());
    a.file = vec!["t.md".into()];
    cases.push((a, "as TEXT, or with one --file F"));
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.file = vec!["t.md".into(), "u.md".into()];
    cases.push((a, "as TEXT, or with one --file F"));
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.column_text = vec!["x".into()];
    cases.push((a, "--text does not go with `table`"));
    for (args, want) in cases {
        let err = args.validate().expect_err(want).to_string();
        assert!(err.contains(want), "{err}");
    }
}

fn empty_map() -> MapPrelim {
    MapPrelim::from_iter(Vec::<(&str, In)>::new())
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
    let block = |id: &str, ty: &str, parent: &str, ext: Option<&str>| {
        MapPrelim::from_iter(vec![
            ("id", In::from(id)),
            ("ty", In::from(ty)),
            ("parent", In::from(parent)),
            ("children", In::from(id)),
            ("data", In::from("{}")),
            ("external_id", ext.map_or(In::Any(Any::Null), In::from)),
            ("external_type", ext.map_or(In::Any(Any::Null), |_| In::from("text"))),
        ])
    };
    blocks.insert(&mut txn, "page", block("page", "page", "", None));
    blocks.insert(&mut txn, "p1", block("p1", "paragraph", "page", Some("tp1")));
    tm.insert(&mut txn, "tp1", TextPrelim::new("First"));
    cm.insert(&mut txn, "p1", ArrayPrelim::from(Vec::<In>::new()));
    cm.insert(&mut txn, "page", ArrayPrelim::from(vec![In::from("p1")]));
    drop(txn);
    doc
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

fn raw_field(doc: &Doc, block_id: &str, key: &str) -> Option<String> {
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let yrs::Out::YMap(document) = data.get(&txn, "document")? else {
        return None;
    };
    let yrs::Out::YMap(blocks) = document.get(&txn, "blocks")? else {
        return None;
    };
    let yrs::Out::YMap(block) = blocks.get(&txn, block_id)? else {
        return None;
    };
    match block.get(&txn, key)? {
        yrs::Out::Any(Any::String(s)) => Some(s.to_string()),
        _ => None,
    }
}

async fn ctx_for(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

struct Added {
    out: Value,
    id: String,
    raw: Doc,
    doc: Document,
    pushes: usize,
}

async fn add_on(server: &MockServer, args: &AddArgs) -> Added {
    let original = sample_doc();
    let bytes = full_state(&original);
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
    let ctx = ctx_for(server).await;
    let out = slash::add(&ctx, args).await.expect("doc add");
    let bodies = bodies.lock().unwrap().clone();
    let pushed: Vec<u8> = bodies.last().expect("a web-update")["doc_state"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_u64().unwrap() as u8)
        .collect();
    let raw = Doc::new();
    let mut txn = raw.transact_mut();
    txn.apply_update(Update::decode_v1(&full_state(&original)).unwrap()).unwrap();
    txn.apply_update(Update::decode_v1(&pushed).unwrap()).unwrap();
    drop(txn);
    let doc = decode_document(&full_state(&raw)).expect("decode");
    let id = out["block_id"].as_str().expect("block_id").to_string();
    Added { out, id, raw, doc, pushes: bodies.len() }
}

fn cell_paragraphs(added: &Added) -> Vec<Vec<String>> {
    let d = &added.doc;
    d.children_map[&added.id]
        .iter()
        .map(|row| {
            assert_eq!(d.blocks[row].ty, "simple_table_row");
            assert_eq!(d.blocks[row].data, json!({}));
            assert_eq!(d.blocks[row].external_id, None);
            assert_eq!(raw_field(&added.raw, row, "parent").as_deref(), Some(added.id.as_str()));
            d.children_map[row]
                .iter()
                .map(|cell| {
                    assert_eq!(d.blocks[cell].ty, "simple_table_cell");
                    assert_eq!(d.blocks[cell].data, json!({}));
                    assert_eq!(d.blocks[cell].external_id, None);
                    assert_eq!(raw_field(&added.raw, cell, "parent").as_deref(), Some(row.as_str()));
                    let inside = &d.children_map[cell];
                    assert_eq!(inside.len(), 1);
                    let paragraph = &inside[0];
                    assert_eq!(d.blocks[paragraph].ty, "paragraph");
                    assert_eq!(d.blocks[paragraph].data, json!({}));
                    assert_eq!(d.blocks[paragraph].external_id.as_deref(), Some(paragraph.as_str()));
                    assert_eq!(raw_field(&added.raw, paragraph, "external_type").as_deref(), Some("text"));
                    assert_eq!(raw_field(&added.raw, paragraph, "parent").as_deref(), Some(cell.as_str()));
                    assert!(d.text_map.contains_key(paragraph));
                    paragraph.clone()
                })
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn doc_add_table_with_markdown_pushes_one_update_with_the_filled_table() {
    let server = MockServer::start_async().await;
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.text = Some(MENU.into());
    let added = add_on(&server, &a).await;
    assert_eq!(added.pushes, 1);
    assert_eq!(added.out["type"], "simple_table");
    assert_eq!(added.out["index"], 1);
    let d = &added.doc;
    let top: Vec<String> = top_level_blocks(d).into_iter().map(|row| row.id).collect();
    assert_eq!(top, vec!["p1".to_string(), added.id.clone()]);
    assert_eq!(d.blocks[&added.id].data, json!({"enable_header_row": true}));
    assert_eq!(d.blocks[&added.id].external_id, None);
    assert_eq!(raw_field(&added.raw, &added.id, "parent").as_deref(), Some("page"));
    let cells = cell_paragraphs(&added);
    assert_eq!(cells.iter().map(Vec::len).collect::<Vec<_>>(), vec![3, 3, 3]);
    assert_eq!(d.text_map[&cells[0][1]], vec![DeltaOp::plain("Price")]);
    assert_eq!(
        d.text_map[&cells[1][0]],
        vec![DeltaOp::with_attributes("Tea", attrs(json!({"bold": true})))]
    );
    assert_eq!(
        d.text_map[&cells[1][2]],
        vec![DeltaOp::with_attributes("site", attrs(json!({"href": "https://example.com"})))]
    );
    assert_eq!(d.text_map[&cells[2][0]], vec![DeltaOp::plain("Milk")]);
    assert!(dangling_ids(d).is_empty());
}

#[tokio::test]
async fn doc_add_table_reads_the_markdown_from_a_file() {
    let server = MockServer::start_async().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("prices.md");
    std::fs::write(&file, format!("{MENU}\n")).unwrap();
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.file = vec![file];
    a.index = Some(0);
    let added = add_on(&server, &a).await;
    assert_eq!(added.out["index"], 0);
    let cells = cell_paragraphs(&added);
    assert_eq!(cells.len(), 3);
    assert_eq!(added.doc.text_map[&cells[2][2]], vec![DeltaOp::plain("corner")]);
}

#[tokio::test]
async fn doc_add_table_with_a_size_pushes_empty_cells_and_no_header_flag() {
    let server = MockServer::start_async().await;
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.rows = Some(2);
    a.cols = Some(4);
    let added = add_on(&server, &a).await;
    assert_eq!(added.doc.blocks[&added.id].data, json!({}));
    let cells = cell_paragraphs(&added);
    assert_eq!(cells.iter().map(Vec::len).collect::<Vec<_>>(), vec![4, 4]);
    for paragraph in cells.iter().flatten() {
        assert_eq!(added.doc.text_map[paragraph], Vec::<DeltaOp>::new());
    }
    assert!(dangling_ids(&added.doc).is_empty());
}

#[tokio::test]
async fn text_that_is_not_a_table_changes_nothing_on_the_server() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    let bytes = full_state(&original);
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/v1/{WS}/collab/{DOC}"));
            then.status(200).json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
    let writes = server
        .mock_async(|when, then| {
            when.method(POST);
            then.status(500);
        })
        .await;
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.text = Some("no table here".into());
    let err = slash::add(&ctx, &a).await.expect_err("not a table").to_string();
    assert!(err.contains("not one Markdown table"), "{err}");
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.file = vec!["/no/such/table.md".into()];
    let err = slash::add(&ctx, &a).await.expect_err("no file").to_string();
    assert!(err.contains("Cannot read"), "{err}");
    assert_eq!(writes.calls_async().await, 0);
}
