use appf_core::collab::Document;
use appf_core::Result;
use appf_doc::actions::DataChange;
use appf_doc::edit::{all_blocks, dangling_ids, insert_media_block};
use appf_doc::layout::{
    change_columns, fold_toggle, set_table, ColumnsChange, TableArgs, TableSettings,
};
use appf_doc::slash::{
    columns_spec, columns_with, insert_tree, table_from_markdown, table_spec, text_spec, AddArgs,
    BlockSpec, Kind, MAX_COLUMNS,
};
use appf_doc::{Cmd, DocCmd};
use clap::Parser;
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::ToJson;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, Transact};

mod common;
use common::*;

#[derive(Debug, Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Debug, Parser)]
struct SettingsOnly {
    #[command(flatten)]
    settings: TableSettings,
}

fn settings(line: &[&str]) -> std::result::Result<TableSettings, clap::Error> {
    let line = std::iter::once("table").chain(line.iter().copied());
    SettingsOnly::try_parse_from(line).map(|cli| cli.settings)
}

fn doc_command(line: &[&str]) -> std::result::Result<DocCmd, clap::Error> {
    let line = ["appf", "doc"].into_iter().chain(line.iter().copied());
    Cli::try_parse_from(line).map(|cli| match cli.cmd {
        Cmd::Doc(command) => command,
        other => panic!("not a doc command: {other:?}"),
    })
}

fn empty_doc() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let children = meta.insert(&mut txn, "children_map", empty_map());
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
    children.insert(&mut txn, "page", ArrayPrelim::from(Vec::<In>::new()));
    drop(txn);
    doc
}

fn doc_with(spec: &BlockSpec) -> (Doc, String) {
    let doc = empty_doc();
    let (id, _) = insert_tree(&doc, spec, None).unwrap();
    (doc, id)
}

fn data(doc: &Doc, id: &str) -> Value {
    decoded(doc).blocks[id].data.clone()
}

fn refused<T: std::fmt::Debug>(doc: &Doc, run: impl FnOnce(&Doc) -> Result<T>) -> String {
    let before = full_state(doc);
    let message = run(doc).unwrap_err().to_string();
    assert_eq!(full_state(doc), before, "a refusal changes nothing");
    assert!(message.contains("Nothing was changed."), "{message}");
    message
}

fn set(doc: &Doc, id: &str, line: &[&str]) -> Result<DataChange> {
    set_table(doc, id, &settings(line).unwrap())
}

fn markdown_table() -> BlockSpec {
    table_from_markdown("| Day | Mon |\n| --- | --- |\n| Work | |\n| Home | |").unwrap()
}

#[test]
fn table_settings_are_stored_as_the_menus_of_the_web_app_store_them() {
    let (doc, id) = doc_with(&markdown_table());
    let line = [
        "--header-row",
        "off",
        "--header-column",
        "on",
        "--row-color",
        "1=lemon",
        "--row-color",
        "2=Azure",
        "--column-color",
        "0=lilac",
        "--column-width",
        "0=143.4",
        "--column-width",
        "1=200",
    ];
    assert!(set(&doc, &id, &line).unwrap().changed);
    assert_eq!(
        data(&doc, &id),
        json!({
            "enable_header_row": false,
            "enable_header_column": true,
            "row_colors": {"1": "bg-color-5", "2": "bg-color-12"},
            "column_colors": {"0": "bg-color-16"},
            "column_widths": {"0": 143.4, "1": 200},
        })
    );
    assert!(!set(&doc, &id, &line).unwrap().changed);
}

#[test]
fn table_settings_that_are_not_named_stay_and_default_takes_one_away() {
    let (doc, id) = doc_with(&BlockSpec {
        data: json!({
            "enable_header_row": true,
            "row_colors": {"0": "bg-color-2", "1": "appflowy_them_color_tint9"},
            "column_colors": null,
            "column_widths": {"0": 150, "1": 150},
            "row_aligns": {"1": "center"},
        }),
        ..table_spec(2, 2)
    });
    let line = [
        "--row-color",
        "0=default",
        "--column-color",
        "1=rose",
        "--column-width",
        "1=default",
    ];
    set(&doc, &id, &line).unwrap();
    assert_eq!(
        data(&doc, &id),
        json!({
            "enable_header_row": true,
            "row_colors": {"1": "appflowy_them_color_tint9"},
            "column_colors": {"1": "bg-color-1"},
            "column_widths": {"0": 150},
            "row_aligns": {"1": "center"},
        })
    );
}

#[test]
fn an_empty_table_gets_a_header_row_and_off_changes_nothing_there() {
    let (doc, id) = doc_with(&table_spec(2, 2));
    let off = ["--header-row", "off", "--row-color", "0=default"];
    assert!(!set(&doc, &id, &off).unwrap().changed);
    assert_eq!(data(&doc, &id), json!({}));
    set(&doc, &id, &["--header-row", "on"]).unwrap();
    assert_eq!(data(&doc, &id), json!({"enable_header_row": true}));
}

#[test]
fn table_settings_are_refused_for_a_line_or_a_block_that_is_not_there() {
    let (doc, id) = doc_with(&markdown_table());
    insert_media_block(&doc, "divider", &json!({}), None).unwrap();
    let blocks = all_blocks(&decoded(&doc));
    let of = |ty: &str| blocks.iter().find(|b| b.ty == ty).unwrap().id.clone();
    for (block, line, why) in [
        (
            id.clone(),
            ["--row-color", "3=rose"],
            "has 3 rows, counted from 0, so there is no row 3",
        ),
        (id.clone(), ["--column-color", "2=rose"], "no column 2"),
        (id.clone(), ["--column-width", "2=200"], "no column 2"),
        (
            of("simple_table_cell"),
            ["--header-row", "on"],
            "It is inside the table",
        ),
        (
            of("divider"),
            ["--header-row", "on"],
            "is a divider block, not a table",
        ),
        ("nope".into(), ["--header-row", "on"], "nope"),
        ("page".into(), ["--header-row", "on"], "not a table"),
    ] {
        let message = refused(&doc, |doc| set(doc, &block, &line));
        assert!(message.contains(why), "{message}");
    }
    let message = refused(&doc, |doc| set(doc, &id, &[]));
    assert!(message.contains("--header-row"), "{message}");
    let twice = ["--row-color", "1=rose", "--row-color", "1=jade"];
    let message = refused(&doc, |doc| set(doc, &id, &twice));
    assert!(message.contains("--row-color names 1 twice"), "{message}");
}

#[test]
fn the_command_line_refuses_a_wrong_table_setting() {
    for (line, why) in [
        (["--column-width", "0=119"], "120 or more"),
        (["--column-width", "0=wide"], "120 or more"),
        (["--column-width", "0=inf"], "120 or more"),
        (["--column-width", "143"], "NUMBER=VALUE"),
        (["--column-width", "-1=143"], "0 is the first"),
        (["--row-color", "one=rose"], "0 is the first"),
        (["--row-color", "1=purple"], "Give one of default, mauve"),
        (["--row-color", "1=#ff0000"], "Give one of default, mauve"),
        (["--header-row", "maybe"], "possible values: on, off"),
    ] {
        let message = settings(&line).unwrap_err().to_string();
        assert!(message.contains(why), "{line:?}: {message}");
    }
}

#[test]
fn a_toggle_folds_and_unfolds_and_keeps_its_other_data() {
    let heading = BlockSpec {
        data: json!({"collapsed": false, "level": 3, "bgColor": "appflowy_them_color_tint4"}),
        ..text_spec(Kind::ToggleHeading3, "More", false, None).unwrap()
    };
    let (doc, id) = doc_with(&heading);
    assert!(fold_toggle(&doc, &id, true).unwrap().changed);
    assert_eq!(
        data(&doc, &id),
        json!({"collapsed": true, "level": 3, "bgColor": "appflowy_them_color_tint4"})
    );
    assert!(!fold_toggle(&doc, &id, true).unwrap().changed);
    assert!(fold_toggle(&doc, &id, false).unwrap().changed);
    assert_eq!(data(&doc, &id), heading.data);
}

#[test]
fn a_toggle_without_a_stored_state_is_unfolded_already() {
    let bare = BlockSpec::with_text("toggle_list", json!({}), Vec::new());
    let (doc, id) = doc_with(&bare);
    assert!(!fold_toggle(&doc, &id, false).unwrap().changed);
    assert!(fold_toggle(&doc, &id, true).unwrap().changed);
    assert_eq!(data(&doc, &id), json!({"collapsed": true}));
}

#[test]
fn only_a_toggle_folds() {
    let inside = text_spec(Kind::Text, "inside", false, None).unwrap();
    let toggle = BlockSpec {
        children: vec![inside],
        ..text_spec(Kind::ToggleList, "More", false, None).unwrap()
    };
    let (doc, id) = doc_with(&toggle);
    let child = decoded(&doc).children_map[&id][0].clone();
    let message = refused(&doc, |doc| fold_toggle(doc, &child, true));
    assert!(message.contains("is a paragraph block"), "{message}");
    assert!(message.contains(&format!("heading {id}")), "{message}");
    refused(&doc, |doc| fold_toggle(doc, "nope", true));
    assert!(doc_command(&["toggle", "P", "B"]).is_err());
    assert!(doc_command(&["toggle", "P", "B", "--fold", "--unfold"]).is_err());
    assert!(doc_command(&["toggle", "P", "-B", "--unfold"]).is_ok());
}

fn columns_of(document: &Document, id: &str) -> Vec<(Vec<String>, f64)> {
    document.children_map[id]
        .iter()
        .map(|column| {
            assert_eq!(document.blocks[column].ty, "simple_column");
            let texts = document.children_map[column]
                .iter()
                .map(|block| {
                    let runs = &document.text_map[block];
                    runs.iter().map(|run| run.insert.as_str()).collect()
                })
                .collect();
            let ratio = document.blocks[column].data["ratio"].as_f64().unwrap();
            (texts, ratio)
        })
        .collect()
}

fn texts(list: &[&str]) -> Vec<String> {
    list.iter().map(|text| text.to_string()).collect()
}

fn new_columns(list: &[&str]) -> Vec<BlockSpec> {
    columns_with(list.len() as u32, &texts(list))
        .unwrap()
        .children
}

fn assert_shares(found: &[(Vec<String>, f64)], wanted: &[(&[&str], f64)]) {
    assert_eq!(found.len(), wanted.len(), "{found:?}");
    for ((text, ratio), (wanted_text, wanted_ratio)) in found.iter().zip(wanted) {
        assert_eq!(text, &texts(wanted_text));
        assert!((ratio - wanted_ratio).abs() < 1e-9, "{found:?}");
    }
}

#[test]
fn a_new_column_goes_last_and_the_others_make_room_for_it() {
    let (doc, id) = doc_with(&columns_with(4, &texts(&["a", "b", "c", "d"])).unwrap());
    let done = change_columns(&doc, &id, &new_columns(&["## e\n\nmore"]), None, None).unwrap();
    assert!(done.changed);
    let after = decoded(&doc);
    assert_eq!(after.children_map[&id].last(), Some(&done.added[0]));
    assert_shares(
        &columns_of(&after, &id),
        &[
            (&["a"], 0.2),
            (&["b"], 0.2),
            (&["c"], 0.2),
            (&["d"], 0.2),
            (&["e", "more"], 0.2),
        ],
    );
    assert!(dangling_ids(&after).is_empty());
    let root = doc.get_or_insert_map("data");
    let stored = serde_json::to_value(root.to_json(&doc.transact())).unwrap();
    assert_eq!(
        stored["document"]["blocks"][&done.added[0]]["parent"],
        json!(id)
    );
}

#[test]
fn new_columns_go_where_at_says_and_uneven_columns_keep_their_proportion() {
    let (doc, id) = doc_with(&columns_with(2, &texts(&["a", "b"])).unwrap());
    change_columns(&doc, &id, &[], None, Some(&[0.75, 0.25])).unwrap();
    change_columns(&doc, &id, &new_columns(&["x", "y"]), Some(1), None).unwrap();
    assert_shares(
        &columns_of(&decoded(&doc), &id),
        &[
            (&["a"], 0.375),
            (&["x"], 0.25),
            (&["y"], 0.25),
            (&["b"], 0.125),
        ],
    );
}

#[test]
fn making_room_for_a_column_leaves_none_narrower_than_ratios_takes() {
    let (doc, id) = doc_with(&columns_with(2, &texts(&["a", "b"])).unwrap());
    change_columns(&doc, &id, &[], None, Some(&[0.9, 0.1])).unwrap();
    let done = change_columns(&doc, &id, &new_columns(&["x"]), None, None).unwrap();
    assert!(
        done.columns.iter().all(|(_, share)| *share >= 0.1),
        "{:?}",
        done.columns
    );
    assert_shares(
        &columns_of(&decoded(&doc), &id),
        &[(&["a"], 17.0 / 30.0), (&["b"], 0.1), (&["x"], 1.0 / 3.0)],
    );
}

#[test]
fn ten_columns_made_from_uneven_ones_are_all_the_narrowest() {
    let (doc, id) = doc_with(&columns_with(2, &texts(&["a", "b"])).unwrap());
    change_columns(&doc, &id, &[], None, Some(&[0.9, 0.1])).unwrap();
    let eight = new_columns(&["1", "2", "3", "4", "5", "6", "7", "8"]);
    let done = change_columns(&doc, &id, &eight, None, None).unwrap();
    assert!(
        done.columns
            .iter()
            .all(|(_, share)| *share >= 0.1 && *share < 0.1 + 1e-9),
        "{:?}",
        done.columns
    );
}

#[test]
fn ratios_set_the_share_of_each_column_and_keep_its_other_data() {
    let mut spec = columns_spec(2);
    spec.children[0].data = json!({"ratio": 0.5, "width": 321.98});
    spec.children[1].data = json!({});
    let (doc, id) = doc_with(&spec);
    let done = change_columns(&doc, &id, &[], None, Some(&[0.6, 0.4])).unwrap();
    let ids = decoded(&doc).children_map[&id].clone();
    assert_eq!(
        done,
        ColumnsChange {
            added: vec![],
            columns: vec![(ids[0].clone(), 0.6), (ids[1].clone(), 0.4)],
            changed: true,
        }
    );
    assert_eq!(data(&doc, &ids[0]), json!({"ratio": 0.6, "width": 321.98}));
    assert_eq!(data(&doc, &ids[1]), json!({"ratio": 0.4}));
    let again = change_columns(&doc, &id, &[], None, Some(&[0.6, 0.4])).unwrap();
    assert!(!again.changed);
}

#[test]
fn ratios_count_the_new_columns_too() {
    let (doc, id) = doc_with(&columns_with(2, &texts(&["a", "b"])).unwrap());
    let shares = [0.2, 0.5, 0.3];
    change_columns(&doc, &id, &new_columns(&["new"]), Some(0), Some(&shares)).unwrap();
    assert_shares(
        &columns_of(&decoded(&doc), &id),
        &[(&["new"], 0.2), (&["a"], 0.5), (&["b"], 0.3)],
    );
}

#[test]
fn wrong_column_changes_are_refused() {
    let (doc, id) = doc_with(&columns_spec(MAX_COLUMNS));
    let one = new_columns(&["x"]);
    let message = refused(&doc, |doc| change_columns(doc, &id, &one, None, None));
    assert!(message.contains("at most 10"), "{message}");

    let (doc, id) = doc_with(&columns_spec(2));
    for (at, shares, why) in [
        (Some(3), None, "--at takes 0 (the left) to 2 (the right)"),
        (None, Some(&[0.5, 0.5][..]), "has 2 share(s) for 3 columns"),
        (None, Some(&[0.5, 0.5, 0.5][..]), "add up to 1.500"),
        (None, Some(&[0.2, 0.2, 0.2][..]), "add up to 0.600"),
    ] {
        let message = refused(&doc, |doc| change_columns(doc, &id, &one, at, shares));
        assert!(message.contains(why), "{message}");
    }
    let column = decoded(&doc).children_map[&id][0].clone();
    let message = refused(&doc, |doc| change_columns(doc, &column, &one, None, None));
    assert!(
        message.contains(&format!("columns block {id}")),
        "{message}"
    );
    refused(&doc, |doc| change_columns(doc, "nope", &one, None, None));
}

#[test]
fn the_command_line_refuses_wrong_column_options() {
    for line in [
        &["columns", "P", "B"][..],
        &["columns", "P", "B", "--at", "0"],
        &["columns", "P", "B", "--ratios", "0.5,0.5", "--at", "0"],
        &["columns", "P", "B", "--ratios", "0.05,0.95"],
        &["columns", "P", "B", "--ratios", "0.5,wide"],
        &["columns", "P", "B", "--ratios", "-0.5,0.5"],
        &["columns", "P", "B", "--ratios", "50,50"],
    ] {
        assert!(doc_command(line).is_err(), "{line:?}");
    }
    assert!(doc_command(&["columns", "P", "-B", "--add", "- a", "--add", ""]).is_ok());
}

#[tokio::test]
async fn doc_add_collapsed_starts_a_toggle_folded() {
    let server = MockServer::start_async().await;
    let original = empty_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let mut args = AddArgs::new(DOC, Kind::ToggleHeading2);
    args.text = Some("More".into());
    args.collapsed = true;
    let out = appf_doc::slash::add(&ctx, &args).await.unwrap();
    let pushed = bodies.lock().unwrap()[0].clone();
    let after = apply_pushed(&original, &pushed);
    assert_eq!(
        data(&after, out["block_id"].as_str().unwrap()),
        json!({"collapsed": true, "level": 2})
    );

    let mut heading = AddArgs::new(DOC, Kind::Heading2);
    heading.collapsed = true;
    let message = heading.validate().unwrap_err().to_string();
    assert!(message.contains("--collapsed does not go with `heading2`"));
}

async fn pushes_of(doc: &Doc, line: &[&str]) -> (Result<()>, Vec<Value>) {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, doc).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let command = doc_command(line).unwrap();
    let ran = appf_doc::run(&ctx, Cmd::Doc(command)).await;
    let bodies = bodies.lock().unwrap().clone();
    (ran, bodies)
}

#[tokio::test]
async fn each_command_sends_one_update_and_nothing_when_nothing_changes() {
    let (doc, table) = doc_with(&markdown_table());
    let toggle = text_spec(Kind::ToggleList, "More", false, None).unwrap();
    let (toggle, _) = insert_tree(&doc, &toggle, None).unwrap();
    let (columns, _) = insert_tree(&doc, &columns_spec(2), None).unwrap();
    for line in [
        &["table", DOC, &table, "--header-column", "on"][..],
        &["toggle", DOC, &toggle, "--fold"],
        &["columns", DOC, &columns, "--add", "Third"],
        &["columns", DOC, &columns, "--ratios", "0.3,0.7"],
    ] {
        let (ran, pushed) = pushes_of(&doc, line).await;
        ran.unwrap();
        assert_eq!(pushed.len(), 1, "{line:?}");
        let after = decoded(&apply_pushed(&doc, &pushed[0]));
        assert!(dangling_ids(&after).is_empty());
    }
    for line in [
        &["table", DOC, &table, "--header-row", "on"][..],
        &["toggle", DOC, &toggle, "--unfold"],
        &["columns", DOC, &columns, "--ratios", "0.5,0.5"],
    ] {
        let (ran, pushed) = pushes_of(&doc, line).await;
        ran.unwrap();
        assert!(pushed.is_empty(), "{line:?}");
    }
    for line in [
        &["table", DOC, &table, "--row-color", "9=rose"][..],
        &["toggle", DOC, &table, "--fold"],
        &["columns", DOC, &table, "--add", "x"],
    ] {
        let (ran, pushed) = pushes_of(&doc, line).await;
        assert!(ran.is_err(), "{line:?}");
        assert!(pushed.is_empty(), "{line:?}");
    }
}

#[test]
fn the_table_command_reads_a_block_id_that_starts_with_a_dash() {
    let read = doc_command(&["table", "P", "-B", "--header-row", "on"]);
    assert!(matches!(read, Ok(DocCmd::Table(TableArgs { .. }))));
}
