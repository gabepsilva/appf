use appf_core::collab::Document;
use appf_core::delta::DeltaOp;
use appf_doc::edit::{dangling_ids, top_level_blocks};
use appf_doc::slash::{
    self, code_spec, columns_with, spec_with_typed_symbols, AddArgs, BlockSpec, Kind,
};
use clap::Parser;
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, Transact};

mod common;
use common::*;

const OTHER: &str = "33333333-3333-3333-3333-333333333333";
const NEW_VIEW: &str = "44444444-4444-4444-4444-444444444444";
const DATABASE: &str = "55555555-5555-5555-5555-555555555555";

fn text_of(spec: &BlockSpec) -> Vec<DeltaOp> {
    spec.text.clone().expect("a block with text")
}

fn attrs(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().cloned().expect("an object")
}

#[test]
fn text_kinds_make_the_type_and_data_of_the_apps() {
    let cases = [
        (Kind::Text, "paragraph", json!({})),
        (Kind::Heading1, "heading", json!({"level": 1})),
        (Kind::Heading2, "heading", json!({"level": 2})),
        (Kind::Heading3, "heading", json!({"level": 3})),
        (Kind::BulletedList, "bulleted_list", json!({})),
        (Kind::NumberedList, "numbered_list", json!({})),
        (Kind::Todo, "todo_list", json!({"checked": false})),
        (Kind::ToggleList, "toggle_list", json!({"collapsed": false})),
        (
            Kind::ToggleHeading1,
            "toggle_list",
            json!({"collapsed": false, "level": 1}),
        ),
        (
            Kind::ToggleHeading2,
            "toggle_list",
            json!({"collapsed": false, "level": 2}),
        ),
        (
            Kind::ToggleHeading3,
            "toggle_list",
            json!({"collapsed": false, "level": 3}),
        ),
        (Kind::Quote, "quote", json!({})),
        (
            Kind::Callout,
            "callout",
            json!({"icon": "📌", "icon_type": "emoji"}),
        ),
    ];
    for (kind, ty, data) in cases {
        let spec = slash::text_spec(kind, "Hello", false, None).expect("a text kind");
        assert_eq!(spec.ty, ty, "{kind:?}");
        assert_eq!(spec.data, data, "{kind:?}");
        assert_eq!(text_of(&spec), vec![DeltaOp::plain("Hello")], "{kind:?}");
        assert!(spec.children.is_empty(), "{kind:?}");
    }
    assert!(slash::text_spec(Kind::Divider, "", false, None).is_none());
}

#[test]
fn todo_checked_and_callout_icon_go_into_the_data() {
    let todo = slash::text_spec(Kind::Todo, "Done", true, None).unwrap();
    assert_eq!(todo.data, json!({"checked": true}));
    let callout = slash::text_spec(Kind::Callout, "Note", false, Some("💡")).unwrap();
    assert_eq!(callout.data, json!({"icon": "💡", "icon_type": "emoji"}));
}

#[test]
fn text_reads_markdown_marks_and_empty_text_is_an_empty_delta() {
    let spec =
        slash::text_spec(Kind::Text, "a **b** [c](https://example.com)", false, None).unwrap();
    assert_eq!(
        text_of(&spec),
        vec![
            DeltaOp::plain("a "),
            DeltaOp::with_attributes("b", attrs(json!({"bold": true}))),
            DeltaOp::plain(" "),
            DeltaOp::with_attributes("c", attrs(json!({"href": "https://example.com"}))),
        ]
    );
    let empty = slash::text_spec(Kind::Heading1, "", false, None).unwrap();
    assert_eq!(empty.text, Some(Vec::new()));
}

#[test]
fn code_keeps_its_text_as_it_is() {
    let spec = slash::code_spec("let a = **b**;\n  c", Some("rust"));
    assert_eq!(spec.ty, "code");
    assert_eq!(spec.data, json!({"language": "rust"}));
    assert_eq!(text_of(&spec), vec![DeltaOp::plain("let a = **b**;\n  c")]);
    assert_eq!(slash::code_spec("", None).data, json!({}));
    assert_eq!(slash::code_spec("", None).text, Some(Vec::new()));
}

#[test]
fn blocks_without_text_have_no_text_entry() {
    let cases = [
        (slash::divider_spec(), "divider", json!({})),
        (
            slash::math_spec("E=mc^2"),
            "math_equation",
            json!({"formula": "E=mc^2"}),
        ),
        (slash::outline_spec(), "outline", json!({})),
        (
            slash::file_spec("https://example.com/a.pdf", "a.pdf", false, 1700),
            "file",
            json!({"url": "https://example.com/a.pdf", "name": "a.pdf", "uploaded_at": 1700, "url_type": 1}),
        ),
        (
            slash::file_spec("https://files.example.com/x", "x.txt", true, 5),
            "file",
            json!({"url": "https://files.example.com/x", "name": "x.txt", "uploaded_at": 5, "url_type": 2}),
        ),
        (
            slash::link_preview_spec("https://example.com", "bookmark"),
            "link_preview",
            json!({"url": "https://example.com", "preview_type": "bookmark"}),
        ),
        (
            slash::link_preview_spec("https://example.com", "embed"),
            "link_preview",
            json!({"url": "https://example.com", "preview_type": "embed"}),
        ),
        (
            slash::gallery_spec(&[
                ("https://example.com/a.png".into(), false),
                ("https://files.example.com/b".into(), true),
            ]),
            "multi_image",
            json!({"images": [
                {"url": "https://example.com/a.png", "type": 2},
                {"url": "https://files.example.com/b", "type": 1},
            ], "layout": 0}),
        ),
        (
            slash::sub_page_spec(NEW_VIEW),
            "sub_page",
            json!({"view_id": NEW_VIEW}),
        ),
        (
            slash::database_spec("grid", DOC, NEW_VIEW, None),
            "grid",
            json!({"parent_id": DOC, "view_id": NEW_VIEW}),
        ),
        (
            slash::database_spec("board", DOC, NEW_VIEW, Some(DATABASE)),
            "board",
            json!({"parent_id": DOC, "view_id": NEW_VIEW, "view_ids": [NEW_VIEW], "database_id": DATABASE}),
        ),
    ];
    for (spec, ty, data) in cases {
        assert_eq!(spec.ty, ty);
        assert_eq!(spec.data, data, "{ty}");
        assert_eq!(spec.text, None, "{ty}");
        assert!(spec.children.is_empty(), "{ty}");
    }
}

#[test]
fn table_is_rows_of_cells_with_one_empty_paragraph_each() {
    let table = slash::table_spec(2, 3);
    assert_eq!(
        (table.ty.as_str(), &table.data, &table.text),
        ("simple_table", &json!({}), &None)
    );
    assert_eq!(table.children.len(), 2);
    for row in &table.children {
        assert_eq!(
            (row.ty.as_str(), &row.data, &row.text),
            ("simple_table_row", &json!({}), &None)
        );
        assert_eq!(row.children.len(), 3);
        for cell in &row.children {
            assert_eq!(
                (cell.ty.as_str(), &cell.data, &cell.text),
                ("simple_table_cell", &json!({}), &None)
            );
            assert_eq!(cell.children.len(), 1);
            let paragraph = &cell.children[0];
            assert_eq!(paragraph.ty, "paragraph");
            assert_eq!(paragraph.text, Some(Vec::new()));
        }
    }
}

#[test]
fn columns_share_the_width_and_hold_one_paragraph_each() {
    for n in [2u32, 3, 4, 5, 10] {
        let columns = slash::columns_spec(n);
        assert_eq!(
            (columns.ty.as_str(), &columns.data, &columns.text),
            ("simple_columns", &json!({}), &None)
        );
        assert_eq!(columns.children.len(), n as usize);
        for column in &columns.children {
            assert_eq!(column.ty, "simple_column");
            assert_eq!(column.data, json!({"ratio": 1.0 / f64::from(n)}));
            assert_eq!(column.text, None);
            assert_eq!(column.children.len(), 1);
            assert_eq!(column.children[0].ty, "paragraph");
        }
    }
}

#[test]
fn inline_items_are_one_character_with_attributes_after_the_text() {
    let link = slash::page_link_spec("See ", OTHER);
    assert_eq!(link.ty, "paragraph");
    assert_eq!(
        text_of(&link),
        vec![
            DeltaOp::plain("See "),
            DeltaOp::with_attributes(
                "$",
                attrs(json!({"mention": {"type": "page", "page_id": OTHER}}))
            ),
        ]
    );
    let date = slash::date_spec("", "2026-01-02T00:00:00.000", false);
    assert_eq!(
        text_of(&date),
        vec![DeltaOp::with_attributes(
            "$",
            attrs(
                json!({"mention": {"type": "date", "date": "2026-01-02T00:00:00.000", "include_time": false}})
            ),
        )]
    );
    let math = slash::inline_math_spec("x: ", "a^2");
    assert_eq!(
        text_of(&math),
        vec![
            DeltaOp::plain("x: "),
            DeltaOp::with_attributes("$", attrs(json!({"formula": "a^2"}))),
        ]
    );
}

#[test]
fn dates_are_checked_and_stored_in_the_apps_form() {
    let today = (2026, 3, 9);
    let ok = |input: Option<&str>| slash::date_value(input, today).expect("a date");
    assert_eq!(ok(None), ("2026-03-09T00:00:00.000".to_string(), false));
    assert_eq!(
        ok(Some("2025-12-24")),
        ("2025-12-24T00:00:00.000".to_string(), false)
    );
    let local = |input: &str| appf_core::mention::date_value(input).expect("a date");
    assert_eq!(ok(Some("2025-12-24T15:30")), local("2025-12-24T15:30"));
    assert!(local("2025-12-24T15:30")
        .0
        .starts_with("2025-12-24T15:30:00.000"));
    assert!(local("2025-12-24T15:30").0.len() > "2025-12-24T15:30:00.000".len());
    assert_eq!(
        ok(Some("2025-12-24 15:30:45")),
        local("2025-12-24T15:30:45")
    );
    assert_eq!(
        ok(Some("2025-12-24T15:30:45Z")),
        ("2025-12-24T15:30:45.000Z".to_string(), true)
    );
    assert_eq!(
        ok(Some("2025-12-24T15:30-05:00")),
        ("2025-12-24T15:30:00.000-05:00".to_string(), true)
    );
    for bad in [
        "tomorrow",
        "2025-13-01",
        "2025-1-1",
        "24/12/2025",
        "2025-12-24T25:00",
        "2025-12-24T10",
        "",
    ] {
        let err = slash::date_value(Some(bad), today)
            .expect_err(bad)
            .to_string();
        assert!(err.contains("YYYY-MM-DD"), "{bad}: {err}");
    }
}

#[test]
fn utc_date_counts_days_right() {
    assert_eq!(slash::utc_date(0), (1970, 1, 1));
    assert_eq!(slash::utc_date(86_399), (1970, 1, 1));
    assert_eq!(slash::utc_date(951_782_400), (2000, 2, 29));
    assert_eq!(slash::utc_date(1_735_689_599), (2024, 12, 31));
    assert_eq!(slash::utc_date(1_735_689_600), (2025, 1, 1));
}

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

fn sample_doc(with_text_map: bool) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let cm = meta.insert(&mut txn, "children_map", empty_map());
    blocks.insert(&mut txn, "page", block("page", "page", "", "page", None));
    if with_text_map {
        let tm = meta.insert(&mut txn, "text_map", empty_map());
        for (id, text) in [("p1", "First"), ("p2", "Second")] {
            let ext = format!("t{id}");
            blocks.insert(&mut txn, id, block(id, "paragraph", "page", id, Some(&ext)));
            tm.insert(&mut txn, ext.as_str(), TextPrelim::new(text));
            cm.insert(&mut txn, id, ArrayPrelim::from(Vec::<In>::new()));
        }
        cm.insert(
            &mut txn,
            "page",
            ArrayPrelim::from(vec![In::from("p1"), In::from("p2")]),
        );
    } else {
        cm.insert(&mut txn, "page", ArrayPrelim::from(Vec::<In>::new()));
    }
    drop(txn);
    doc
}

fn root_ids(d: &Document) -> Vec<String> {
    top_level_blocks(d).into_iter().map(|r| r.id).collect()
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

#[test]
fn a_text_block_lands_at_the_index_with_its_text_under_its_own_id() {
    let doc = sample_doc(true);
    let spec = slash::text_spec(Kind::Heading2, "A **b**", false, None).unwrap();
    let (id, at) = slash::insert_tree(&doc, &spec, Some(1)).expect("insert");
    assert_eq!(at, 1);
    let d = decoded(&doc);
    assert_eq!(root_ids(&d), vec!["p1", id.as_str(), "p2"]);
    let entry = &d.blocks[&id];
    assert_eq!(entry.ty, "heading");
    assert_eq!(entry.data, json!({"level": 2}));
    assert_eq!(entry.children, id);
    assert_eq!(entry.external_id.as_deref(), Some(id.as_str()));
    assert_eq!(
        raw_field(&doc, &id, "external_type").as_deref(),
        Some("text")
    );
    assert_eq!(raw_field(&doc, &id, "parent").as_deref(), Some("page"));
    assert_eq!(d.children_map[&id], Vec::<String>::new());
    assert_eq!(
        d.text_map[&id],
        vec![
            DeltaOp::plain("A "),
            DeltaOp::with_attributes("b", attrs(json!({"bold": true}))),
        ]
    );
    assert!(dangling_ids(&d).is_empty());
}

#[test]
fn an_index_past_the_end_means_the_end_and_an_empty_text_still_has_an_entry() {
    let doc = sample_doc(true);
    let spec = slash::text_spec(Kind::Quote, "", false, None).unwrap();
    let (id, at) = slash::insert_tree(&doc, &spec, Some(99)).expect("insert");
    assert_eq!(at, 2);
    let d = decoded(&doc);
    assert_eq!(root_ids(&d), vec!["p1", "p2", id.as_str()]);
    assert_eq!(d.blocks[&id].external_id.as_deref(), Some(id.as_str()));
    assert!(d
        .text_map
        .get(&id)
        .is_some_and(|ops| ops.iter().all(|op| op.insert.is_empty())));
}

#[test]
fn a_block_without_text_has_null_text_fields() {
    let doc = sample_doc(true);
    let (id, at) = slash::insert_tree(&doc, &slash::divider_spec(), None).expect("insert");
    assert_eq!(at, 2);
    let d = decoded(&doc);
    assert_eq!(d.blocks[&id].ty, "divider");
    assert_eq!(d.blocks[&id].external_id, None);
    assert_eq!(raw_field(&doc, &id, "external_type"), None);
    assert!(!d.text_map.contains_key(&id));
    assert_eq!(d.children_map[&id], Vec::<String>::new());
}

#[test]
fn a_table_is_written_with_every_child_list_and_parent() {
    let doc = sample_doc(true);
    let (table, _) = slash::insert_tree(&doc, &slash::table_spec(2, 2), Some(0)).expect("insert");
    let d = decoded(&doc);
    assert_eq!(root_ids(&d)[0], table);
    assert_eq!(raw_field(&doc, &table, "parent").as_deref(), Some("page"));
    assert_eq!(d.blocks[&table].external_id, None);
    let rows = d.children_map[&table].clone();
    assert_eq!(rows.len(), 2);
    let mut paragraphs = 0;
    for row in &rows {
        assert_eq!(d.blocks[row].ty, "simple_table_row");
        assert_eq!(
            raw_field(&doc, row, "parent").as_deref(),
            Some(table.as_str())
        );
        let cells = d.children_map[row].clone();
        assert_eq!(cells.len(), 2);
        for cell in &cells {
            assert_eq!(d.blocks[cell].ty, "simple_table_cell");
            assert_eq!(d.blocks[cell].external_id, None);
            assert_eq!(
                raw_field(&doc, cell, "parent").as_deref(),
                Some(row.as_str())
            );
            let inside = d.children_map[cell].clone();
            assert_eq!(inside.len(), 1);
            let paragraph = &inside[0];
            assert_eq!(d.blocks[paragraph].ty, "paragraph");
            assert_eq!(
                raw_field(&doc, paragraph, "parent").as_deref(),
                Some(cell.as_str())
            );
            assert_eq!(
                d.blocks[paragraph].external_id.as_deref(),
                Some(paragraph.as_str())
            );
            assert!(d.text_map.contains_key(paragraph));
            paragraphs += 1;
        }
    }
    assert_eq!(paragraphs, 4);
    assert_eq!(d.blocks.len(), 14);
    assert!(dangling_ids(&d).is_empty());
}

#[test]
fn a_document_without_a_text_map_gets_one() {
    let doc = sample_doc(false);
    let spec = slash::text_spec(Kind::Text, "Hi", false, None).unwrap();
    let (id, at) = slash::insert_tree(&doc, &spec, None).expect("insert");
    assert_eq!(at, 0);
    let d = decoded(&doc);
    assert_eq!(d.text_map[&id], vec![DeltaOp::plain("Hi")]);
}

#[test]
fn mention_attributes_survive_the_write() {
    let doc = sample_doc(true);
    let (id, _) =
        slash::insert_tree(&doc, &slash::page_link_spec("See ", OTHER), None).expect("insert");
    let d = decoded(&doc);
    assert_eq!(
        d.text_map[&id],
        vec![
            DeltaOp::plain("See "),
            DeltaOp::with_attributes(
                "$",
                attrs(json!({"mention": {"type": "page", "page_id": OTHER}}))
            ),
        ]
    );
}

#[derive(Debug, Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: appf_doc::Cmd,
}

fn parse(args: &[&str]) -> Result<AddArgs, clap::Error> {
    let mut line = vec!["appf", "doc", "add"];
    line.extend_from_slice(args);
    match Cli::try_parse_from(line)?.cmd {
        appf_doc::Cmd::Doc(appf_doc::DocCmd::Add(args)) => Ok(*args),
        other => panic!("not doc add: {other:?}"),
    }
}

#[test]
fn the_command_line_reads_kind_text_and_options() {
    let args = parse(&[
        "Space/Page",
        "todo",
        "Buy milk",
        "--checked",
        "--index",
        "0",
    ])
    .unwrap();
    assert_eq!(args.path, "Space/Page");
    assert_eq!(args.kind, Kind::Todo);
    assert_eq!(args.text.as_deref(), Some("Buy milk"));
    assert!(args.checked);
    assert_eq!(args.index, Some(0));
    for (word, kind) in [
        ("paragraph", Kind::Text),
        ("h1", Kind::Heading1),
        ("heading3", Kind::Heading3),
        ("toggle-heading2", Kind::ToggleHeading2),
        ("link-preview", Kind::Bookmark),
        ("photo-gallery", Kind::Gallery),
        ("simple-table", Kind::Table),
        ("sub-page", Kind::SubPage),
        ("link-to-page", Kind::PageLink),
        ("kanban", Kind::Board),
        ("linked-kanban", Kind::LinkedBoard),
        ("gallery", Kind::Gallery),
        ("gallery-database", Kind::GalleryDatabase),
        ("database-gallery", Kind::GalleryDatabase),
        ("linked-gallery", Kind::LinkedGallery),
        ("timeline", Kind::Timeline),
        ("linked-dashboard", Kind::LinkedDashboard),
    ] {
        assert_eq!(parse(&["P", word]).unwrap().kind, kind, "{word}");
    }
    let gallery = parse(&[
        "P",
        "gallery",
        "--url",
        "https://example.com/a.png",
        "--url",
        "https://example.com/b.png",
    ])
    .unwrap();
    assert_eq!(gallery.url.len(), 2);
    assert!(parse(&["P", "ai-writer"]).is_err());
    assert!(parse(&["P"]).is_err());
}

#[test]
fn every_kind_has_a_name_people_can_type() {
    use clap::ValueEnum;
    for kind in Kind::value_variants() {
        let name = kind.name();
        assert!(!name.is_empty());
        assert_eq!(parse(&["P", &name]).unwrap().kind, *kind);
    }
}

fn args(kind: Kind) -> AddArgs {
    AddArgs::new(DOC, kind)
}

#[test]
fn wrong_arguments_are_refused_with_what_to_do() {
    let mut cases: Vec<(AddArgs, &str)> = Vec::new();
    let mut a = args(Kind::Heading1);
    a.checked = true;
    cases.push((a, "--checked does not go with `heading1`"));
    let mut a = args(Kind::Divider);
    a.text = Some("x".into());
    cases.push((a, "TEXT does not go with `divider`"));
    let mut a = args(Kind::Text);
    a.url = vec!["https://example.com".into()];
    cases.push((a, "--url does not go with `text`"));
    let mut a = args(Kind::File);
    a.url = vec!["https://example.com/a".into()];
    a.file = vec!["a.txt".into()];
    cases.push((a, "one --url LINK or one --file LOCAL, not more"));
    let mut a = args(Kind::File);
    a.url = vec!["ftp://example.com/a".into()];
    cases.push((a, "not an http(s) link"));
    let mut a = args(Kind::Image);
    a.file = vec!["/no/such/file.png".into()];
    cases.push((a, "No file at"));
    cases.push((args(Kind::Bookmark), "needs one --url LINK"));
    cases.push((args(Kind::Gallery), "at least one image"));
    let mut a = args(Kind::Columns);
    a.cols = Some(11);
    cases.push((a, "--count 2 to 10"));
    let mut a = args(Kind::Table);
    a.rows = Some(0);
    cases.push((a, "--rows 1 to 100"));
    let mut a = args(Kind::Table);
    a.cols = Some(51);
    cases.push((a, "add it with `appf doc append <PATH>`"));
    cases.push((args(Kind::PageLink), "needs --page PATH"));
    cases.push((args(Kind::InlineMath), "needs --formula"));
    let mut a = args(Kind::Date);
    a.date = Some("next week".into());
    cases.push((a, "YYYY-MM-DD"));
    let mut a = args(Kind::Math);
    a.text = Some("a".into());
    a.formula = Some("b".into());
    cases.push((a, "formula once"));
    let mut a = args(Kind::Code);
    a.text = Some("a".into());
    a.file = vec!["a.rs".into()];
    cases.push((a, "code once"));
    let mut a = args(Kind::SubPage);
    a.text = Some("a".into());
    a.name = Some("b".into());
    cases.push((a, "name once"));
    let mut a = args(Kind::Audio);
    a.url = vec!["https://example.com/talk.html".into()];
    cases.push((a, "not an audio file"));
    let mut a = args(Kind::Pdf);
    a.url = vec!["https://example.com/paper.html".into()];
    cases.push((a, "not a PDF"));
    let mut a = args(Kind::Pdf);
    a.file = vec!["notes.txt".into()];
    cases.push((a, "not a PDF"));
    let mut a = args(Kind::Audio);
    a.file = vec!["a.mp3".into(), "b.mp3".into()];
    cases.push((a, "one --url LINK or one --file LOCAL, not more"));
    cases.push((args(Kind::LinkedGrid), "needs --db PATH"));
    cases.push((args(Kind::LinkedFeed), "needs --db PATH"));
    let mut a = args(Kind::GalleryDatabase);
    a.url = vec!["https://example.com/a.png".into()];
    cases.push((a, "--url does not go with `gallery-database`"));
    for (args, want) in cases {
        let err = args.validate().expect_err(want).to_string();
        assert!(err.contains(want), "{:?}: {err}", args.kind);
    }
}

struct Added {
    out: Value,
    id: String,
    doc: Document,
    pushes: usize,
}

async fn add_on(server: &MockServer, args: &AddArgs) -> Added {
    let original = sample_doc(true);
    mock_collab_get(server, &original).await;
    let bodies = mock_web_update(server).await;
    let ctx = ctx_for(server).await;
    let out = slash::add(&ctx, args).await.expect("doc add");
    let bodies = bodies.lock().unwrap().clone();
    let after = apply_pushed(&original, bodies.last().expect("a web-update"));
    let id = out["block_id"].as_str().expect("block_id").to_string();
    Added {
        out,
        id,
        doc: decoded(&after),
        pushes: bodies.len(),
    }
}

#[tokio::test]
async fn todo_pushes_one_update_with_the_block_at_the_index() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::Todo);
    a.text = Some("Buy *milk*".into());
    a.checked = true;
    a.index = Some(0);
    let added = add_on(&server, &a).await;
    assert_eq!(added.pushes, 1);
    assert_eq!(root_ids(&added.doc), vec![added.id.as_str(), "p1", "p2"]);
    let entry = &added.doc.blocks[&added.id];
    assert_eq!(entry.ty, "todo_list");
    assert_eq!(entry.data, json!({"checked": true}));
    assert_eq!(
        added.doc.text_map[&added.id],
        vec![
            DeltaOp::plain("Buy "),
            DeltaOp::with_attributes("milk", attrs(json!({"italic": true}))),
        ]
    );
    assert_eq!(added.out["type"], "todo_list");
    assert_eq!(added.out["kind"], "todo");
    assert_eq!(added.out["index"], 0);
    assert_eq!(added.out["view_id"], DOC);
    assert_eq!(added.out["data"], json!({"checked": true}));
    assert!(dangling_ids(&added.doc).is_empty());
}

#[tokio::test]
async fn each_simple_kind_pushes_its_type_and_data() {
    let with = |kind: Kind, set: fn(&mut AddArgs)| {
        let mut a = args(kind);
        set(&mut a);
        a
    };
    let cases = vec![
        (with(Kind::Divider, |_| {}), "divider", json!({})),
        (with(Kind::Outline, |_| {}), "outline", json!({})),
        (
            with(Kind::Math, |a| a.text = Some("x^2".into())),
            "math_equation",
            json!({"formula": "x^2"}),
        ),
        (
            with(Kind::Math, |a| a.formula = Some("y".into())),
            "math_equation",
            json!({"formula": "y"}),
        ),
        (
            with(Kind::Bookmark, |a| {
                a.url = vec!["https://example.com/x".into()]
            }),
            "link_preview",
            json!({"url": "https://example.com/x", "preview_type": "bookmark"}),
        ),
        (
            with(Kind::Embed, |a| {
                a.url = vec!["https://example.com/v".into()]
            }),
            "link_preview",
            json!({"url": "https://example.com/v", "preview_type": "embed"}),
        ),
        (
            with(Kind::Gallery, |a| {
                a.url = vec![
                    "https://example.com/a.png".into(),
                    "https://example.com/b.png".into(),
                ]
            }),
            "multi_image",
            json!({"images": [
                {"url": "https://example.com/a.png", "type": 2},
                {"url": "https://example.com/b.png", "type": 2},
            ], "layout": 0}),
        ),
        (
            with(Kind::Code, |a| {
                a.text = Some("x = 1".into());
                a.language = Some("python".into());
            }),
            "code",
            json!({"language": "python"}),
        ),
        (
            with(Kind::Mermaid, |_| {}),
            "code",
            json!({"language": "mermaid"}),
        ),
        (
            with(Kind::Callout, |a| a.icon = Some("💡".into())),
            "callout",
            json!({"icon": "💡", "icon_type": "emoji"}),
        ),
        (
            with(Kind::ToggleHeading2, |a| a.text = Some("T".into())),
            "toggle_list",
            json!({"collapsed": false, "level": 2}),
        ),
    ];
    for (a, ty, data) in cases {
        let server = MockServer::start_async().await;
        let added = add_on(&server, &a).await;
        let entry = &added.doc.blocks[&added.id];
        assert_eq!(entry.ty, ty, "{:?}", a.kind);
        assert_eq!(entry.data, data, "{:?}", a.kind);
        assert_eq!(root_ids(&added.doc).last(), Some(&added.id), "{:?}", a.kind);
        assert!(dangling_ids(&added.doc).is_empty(), "{:?}", a.kind);
    }
}

#[tokio::test]
async fn mermaid_starts_with_the_web_apps_sample_and_code_reads_a_file() {
    let server = MockServer::start_async().await;
    let added = add_on(&server, &args(Kind::Mermaid)).await;
    assert_eq!(
        added.doc.text_map[&added.id],
        vec![DeltaOp::plain(slash::MERMAID_SAMPLE)]
    );

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.rs");
    std::fs::write(&file, "fn a() {}\nfn b() {}\n").unwrap();
    let mut a = args(Kind::Code);
    a.file = vec![file];
    let server = MockServer::start_async().await;
    let added = add_on(&server, &a).await;
    assert_eq!(
        added.doc.text_map[&added.id],
        vec![DeltaOp::plain("fn a() {}\nfn b() {}")]
    );
    assert_eq!(added.doc.blocks[&added.id].data, json!({}));
}

#[tokio::test]
async fn table_and_columns_push_their_children() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::Table);
    a.rows = Some(3);
    let added = add_on(&server, &a).await;
    let rows = &added.doc.children_map[&added.id];
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert_eq!(added.doc.children_map[row].len(), 2);
    }
    assert!(dangling_ids(&added.doc).is_empty());

    let server = MockServer::start_async().await;
    let mut a = args(Kind::Columns);
    a.cols = Some(4);
    let added = add_on(&server, &a).await;
    assert_eq!(added.doc.blocks[&added.id].ty, "simple_columns");
    let columns = &added.doc.children_map[&added.id];
    assert_eq!(columns.len(), 4);
    for column in columns {
        assert_eq!(added.doc.blocks[column].data, json!({"ratio": 0.25}));
        let inside = &added.doc.children_map[column];
        assert_eq!(inside.len(), 1);
        assert_eq!(added.doc.blocks[&inside[0]].ty, "paragraph");
    }
}

#[tokio::test]
async fn file_from_a_link_takes_its_name_from_the_link() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::File);
    a.url = vec!["https://example.com/docs/report.pdf?v=2".into()];
    let added = add_on(&server, &a).await;
    let data = &added.doc.blocks[&added.id].data;
    assert_eq!(added.doc.blocks[&added.id].ty, "file");
    assert_eq!(data["url"], "https://example.com/docs/report.pdf?v=2");
    assert_eq!(data["name"], "report.pdf");
    assert_eq!(data["url_type"], 1);
    assert!(data["uploaded_at"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn file_and_gallery_upload_into_the_documents_storage() {
    let server = MockServer::start_async().await;
    let put = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/file_storage/{WS}/v1/blob/{DOC}"));
            then.status(200)
                .json_body(ok(json!({"file_id": "abc.txt"})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, b"hello").unwrap();
    let mut a = args(Kind::File);
    a.file = vec![file.clone()];
    let added = add_on(&server, &a).await;
    put.assert_async().await;
    let stored = format!(
        "{}/api/file_storage/{WS}/v1/blob/{DOC}/abc.txt",
        server.base_url()
    );
    let data = &added.doc.blocks[&added.id].data;
    assert_eq!(data["url"], stored);
    assert_eq!(data["name"], "notes.txt");
    assert_eq!(data["url_type"], 2);

    let server = MockServer::start_async().await;
    let put = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/file_storage/{WS}/v1/blob/{DOC}"));
            then.status(200)
                .json_body(ok(json!({"file_id": "abc.txt"})));
        })
        .await;
    let mut a = args(Kind::Gallery);
    a.url = vec!["https://example.com/a.png".into()];
    a.file = vec![file];
    let added = add_on(&server, &a).await;
    put.assert_async().await;
    let stored = format!(
        "{}/api/file_storage/{WS}/v1/blob/{DOC}/abc.txt",
        server.base_url()
    );
    assert_eq!(
        added.doc.blocks[&added.id].data,
        json!({"images": [
            {"url": "https://example.com/a.png", "type": 2},
            {"url": stored, "type": 1},
        ], "layout": 0})
    );
}

#[tokio::test]
async fn image_and_video_kinds_make_what_doc_image_and_doc_video_make() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::Image);
    a.url = vec!["https://example.com/a.png".into()];
    a.index = Some(0);
    let added = add_on(&server, &a).await;
    assert_eq!(root_ids(&added.doc)[0], added.id);
    assert_eq!(added.doc.blocks[&added.id].ty, "image");
    assert_eq!(
        added.doc.blocks[&added.id].data,
        appf_doc::ops::image_data("https://example.com/a.png", false, None)
    );
    assert_eq!(added.out["kind"], "image");

    let server = MockServer::start_async().await;
    let mut a = args(Kind::Video);
    a.url = vec!["https://example.com/v.mp4".into()];
    a.name = Some("Clip".into());
    let added = add_on(&server, &a).await;
    let data = &added.doc.blocks[&added.id].data;
    assert_eq!(added.doc.blocks[&added.id].ty, "video");
    assert_eq!(data["name"], "Clip");
    assert_eq!(data["url_type"], "network");
    assert_eq!(data["video_type"], 2);
}

#[tokio::test]
async fn audio_from_a_link_is_an_audio_block_with_the_data_of_the_web_app() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::Audio);
    a.url = vec!["https://example.com/sounds/talk.mp3?v=2".into()];
    let added = add_on(&server, &a).await;
    let block = &added.doc.blocks[&added.id];
    assert_eq!(block.ty, "audio");
    assert_eq!(added.out["kind"], "audio");
    let mut data = block.data.clone();
    assert!(data["uploaded_at"].as_i64().unwrap() > 0);
    data.as_object_mut().unwrap().remove("uploaded_at");
    assert_eq!(
        data,
        json!({
            "url": "https://example.com/sounds/talk.mp3?v=2", "name": "talk.mp3",
            "url_type": "network", "retry_local_url": "", "pending_upload_id": "",
            "upload_error": false, "upload_error_code": null,
        })
    );
}

#[tokio::test]
async fn audio_and_pdf_files_upload_and_point_at_the_cloud_copy() {
    for (kind, file_name, ty) in [
        (Kind::Audio, "tone.wav", "audio"),
        (Kind::Pdf, "paper.pdf", "pdf"),
    ] {
        let server = MockServer::start_async().await;
        let put = server
            .mock_async(|when, then| {
                when.method(PUT)
                    .path(format!("/api/file_storage/{WS}/v1/blob/{DOC}"));
                then.status(200)
                    .json_body(ok(json!({"file_id": "stored.bin"})));
            })
            .await;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(file_name);
        std::fs::write(&file, b"data").unwrap();
        let mut a = args(kind);
        a.file = vec![file];
        let added = add_on(&server, &a).await;
        put.assert_async().await;
        let stored = format!(
            "{}/api/file_storage/{WS}/v1/blob/{DOC}/stored.bin",
            server.base_url()
        );
        let block = &added.doc.blocks[&added.id];
        assert_eq!(block.ty, ty);
        let mut data = block.data.clone();
        assert!(data["uploaded_at"].as_i64().unwrap() > 0);
        data.as_object_mut().unwrap().remove("uploaded_at");
        let mut want = json!({
            "url": stored, "name": file_name, "url_type": "cloud",
            "retry_local_url": "", "pending_upload_id": "",
        });
        if kind == Kind::Audio {
            let map = want.as_object_mut().unwrap();
            map.insert("upload_error".into(), json!(false));
            map.insert("upload_error_code".into(), json!(null));
        }
        assert_eq!(data, want, "{ty}");
    }
}

#[tokio::test]
async fn pdf_from_a_link_is_a_pdf_view_and_the_file_kind_stays_an_attachment() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::Pdf);
    a.url = vec!["https://example.com/docs/paper.pdf".into()];
    a.name = Some("The paper".into());
    let added = add_on(&server, &a).await;
    let block = &added.doc.blocks[&added.id];
    assert_eq!(block.ty, "pdf");
    let mut data = block.data.clone();
    data.as_object_mut().unwrap().remove("uploaded_at");
    assert_eq!(
        data,
        json!({
            "url": "https://example.com/docs/paper.pdf", "name": "The paper",
            "url_type": "network", "retry_local_url": "", "pending_upload_id": "",
            "needPassword": false, "upload_error": false,
        })
    );

    let server = MockServer::start_async().await;
    let mut a = args(Kind::File);
    a.url = vec!["https://example.com/docs/paper.pdf".into()];
    let added = add_on(&server, &a).await;
    assert_eq!(added.doc.blocks[&added.id].ty, "file");
}

#[tokio::test]
async fn sub_page_creates_the_child_page_then_points_at_it() {
    let server = MockServer::start_async().await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/page-view"))
                .json_body(json!({"parent_view_id": DOC, "layout": 0, "name": "Child"}));
            then.status(200).json_body(ok(json!({"view_id": NEW_VIEW})));
        })
        .await;
    let mut a = args(Kind::SubPage);
    a.text = Some("Child".into());
    let added = add_on(&server, &a).await;
    create.assert_async().await;
    assert_eq!(added.doc.blocks[&added.id].ty, "sub_page");
    assert_eq!(
        added.doc.blocks[&added.id].data,
        json!({"view_id": NEW_VIEW})
    );
    assert_eq!(added.out["created_view_id"], NEW_VIEW);
}

#[tokio::test]
async fn sub_page_without_a_name_sends_none() {
    let server = MockServer::start_async().await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/page-view"))
                .json_body(json!({"parent_view_id": DOC, "layout": 0}));
            then.status(200).json_body(ok(json!({"view_id": NEW_VIEW})));
        })
        .await;
    add_on(&server, &args(Kind::SubPage)).await;
    create.assert_async().await;
}

#[tokio::test]
async fn page_link_date_and_inline_math_push_a_paragraph_with_attributes() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::PageLink);
    a.text = Some("See ".into());
    a.page = Some(OTHER.into());
    let added = add_on(&server, &a).await;
    assert_eq!(added.doc.blocks[&added.id].ty, "paragraph");
    assert_eq!(
        added.doc.text_map[&added.id],
        vec![
            DeltaOp::plain("See "),
            DeltaOp::with_attributes(
                "$",
                attrs(json!({"mention": {"type": "page", "page_id": OTHER}}))
            ),
        ]
    );

    let server = MockServer::start_async().await;
    let mut a = args(Kind::Date);
    a.date = Some("2026-02-03T09:05".into());
    let added = add_on(&server, &a).await;
    assert_eq!(
        added.doc.text_map[&added.id],
        vec![DeltaOp::with_attributes(
            "$",
            attrs(
                json!({"mention": {"type": "date", "date": appf_core::mention::date_value("2026-02-03T09:05").unwrap().0, "include_time": true}})
            ),
        )]
    );

    let server = MockServer::start_async().await;
    let mut a = args(Kind::InlineMath);
    a.formula = Some("a^2".into());
    let added = add_on(&server, &a).await;
    assert_eq!(
        added.doc.text_map[&added.id],
        vec![DeltaOp::with_attributes(
            "$",
            attrs(json!({"formula": "a^2"}))
        )]
    );
}

#[tokio::test]
async fn new_databases_are_created_under_the_page_with_the_right_layout() {
    for (kind, ty, layout) in [
        (Kind::Grid, "grid", 1),
        (Kind::Board, "board", 2),
        (Kind::Calendar, "calendar", 3),
    ] {
        let server = MockServer::start_async().await;
        let create = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path(format!("/api/workspace/{WS}/page-view"))
                    .json_body(json!({"parent_view_id": DOC, "layout": layout, "name": "Tasks"}));
                then.status(200)
                    .json_body(ok(json!({"view_id": NEW_VIEW, "database_id": DATABASE})));
            })
            .await;
        let mut a = args(kind);
        a.name = Some("Tasks".into());
        let added = add_on(&server, &a).await;
        create.assert_async().await;
        assert_eq!(added.doc.blocks[&added.id].ty, ty);
        assert_eq!(
            added.doc.blocks[&added.id].data,
            json!({"parent_id": DOC, "view_id": NEW_VIEW, "view_ids": [NEW_VIEW], "database_id": DATABASE})
        );
        assert_eq!(added.out["created_view_id"], NEW_VIEW);
        assert_eq!(added.out["database_id"], DATABASE);
    }
}

#[tokio::test]
async fn a_view_whose_block_is_refused_is_named_with_the_way_to_remove_it() {
    for (kind, advice) in [
        (
            Kind::SubPage,
            format!("Remove it with `appf page trash {NEW_VIEW}`"),
        ),
        (
            Kind::Grid,
            "find that database with `appf ls <PATH>`".to_string(),
        ),
    ] {
        let server = MockServer::start_async().await;
        mock_collab_get(&server, &sample_doc(true)).await;
        server
            .mock_async(|when, then| {
                when.method(POST)
                    .path(format!("/api/workspace/{WS}/page-view"));
                then.status(200).json_body(ok(json!({"view_id": NEW_VIEW})));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(POST)
                    .path(format!("/api/workspace/v1/{WS}/collab/{DOC}/web-update"));
                then.status(403)
                    .json_body(json!({"code": 1012, "message": "not allowed"}));
            })
            .await;
        let ctx = ctx_for(&server).await;
        let error = slash::add(&ctx, &args(kind)).await.unwrap_err().to_string();
        assert!(
            error.contains(&format!(
                "{NEW_VIEW} was created, but its block was not added"
            )),
            "{error}"
        );
        assert!(error.contains(&advice), "{error}");
    }
}

async fn mock_folder_with_database(server: &MockServer) -> httpmock::Mock<'_> {
    let folder = server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(json!({
                "view_id": WS, "name": "Workspace", "children": [{
                    "view_id": "66666666-6666-6666-6666-666666666666", "name": "General", "children": [
                        {"view_id": OTHER, "name": "Tasks", "layout": 1, "children": []},
                        {"view_id": DOC, "name": "Notes", "layout": 0, "children": []},
                    ],
                }],
            })));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database"));
            then.status(200).json_body(ok(json!([
                {"id": "77777777-7777-7777-7777-777777777777", "views": [{"view_id": "88888888-8888-8888-8888-888888888888", "name": "Else", "layout": 1}]},
                {"id": DATABASE, "views": [{"view_id": OTHER, "name": "Tasks", "layout": 1}]},
            ])));
        })
        .await;
    folder
}

#[tokio::test]
async fn a_link_to_a_page_by_path_in_a_document_by_path_reads_the_folder_once() {
    let server = MockServer::start_async().await;
    let folder = mock_folder_with_database(&server).await;
    let original = sample_doc(true);
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new("General/Notes", Kind::PageLink);
    a.page = Some("General/Tasks".into());
    let out = slash::add(&ctx, &a).await.expect("doc add");
    folder.assert_calls_async(1).await;
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1);
    let after = decoded(&apply_pushed(&original, &bodies[0]));
    assert_eq!(
        after.text_map[out["block_id"].as_str().expect("block_id")],
        vec![DeltaOp::with_attributes(
            "$",
            attrs(json!({"mention": {"type": "page", "page_id": OTHER}}))
        )]
    );
}

#[tokio::test]
async fn a_linked_database_by_path_in_a_document_by_path_reads_the_folder_once() {
    let server = MockServer::start_async().await;
    let folder = mock_folder_with_database(&server).await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/page-view/{DOC}/database-view"))
                .json_body(json!({
                    "parent_view_id": DOC, "database_id": DATABASE, "layout": 1,
                    "name": "View of Tasks", "embedded": true,
                }));
            then.status(200).json_body(ok(json!({"view_id": NEW_VIEW})));
        })
        .await;
    mock_collab_get(&server, &sample_doc(true)).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new("General/Notes", Kind::LinkedGrid);
    a.db = Some("General/Tasks".into());
    let out = slash::add(&ctx, &a).await.expect("doc add");
    folder.assert_calls_async(1).await;
    create.assert_async().await;
    assert_eq!(out["database_id"], DATABASE);
    assert_eq!(bodies.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn security_a_link_to_a_page_whose_view_id_would_leave_its_path_segment_is_refused_and_nothing_is_pushed(
) {
    for (hostile, refusal) in [
        ("../../admin", "cannot go into a request path"),
        ("a/b", "cannot go into a request path"),
        ("a?x=1", "cannot go into a request path"),
        ("%2e%2e", "cannot go into a request path"),
        ("", "'General/Elsewhere' has no view id"),
    ] {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path(format!("/api/workspace/{WS}/folder"));
                then.status(200).json_body(ok(json!({
                    "view_id": WS, "name": "Workspace", "children": [{
                        "view_id": "66666666-6666-6666-6666-666666666666", "name": "General", "children": [
                            {"view_id": DOC, "name": "Notes", "layout": 0, "children": []},
                            {"view_id": hostile, "name": "Elsewhere", "layout": 0, "children": []},
                        ],
                    }],
                })));
            })
            .await;
        mock_collab_get(&server, &sample_doc(true)).await;
        let bodies = mock_web_update(&server).await;
        let ctx = ctx_for(&server).await;
        for path in ["General/Notes", DOC] {
            let mut a = AddArgs::new(path, Kind::PageLink);
            a.page = Some("General/Elsewhere".into());
            let text = slash::add(&ctx, &a).await.expect_err("refused").to_string();
            assert!(text.contains(refusal), "{hostile:?} in {path}: {text}");
        }
        assert!(bodies.lock().unwrap().is_empty(), "{hostile:?}");
    }
}

#[tokio::test]
async fn linked_kinds_ask_for_a_view_of_the_database_inside_the_page() {
    for (kind, ty, layout, db_arg) in [
        (Kind::LinkedGrid, "grid", 1, "General/Tasks"),
        (Kind::LinkedBoard, "board", 2, OTHER),
        (Kind::LinkedCalendar, "calendar", 3, DATABASE),
    ] {
        let server = MockServer::start_async().await;
        mock_folder_with_database(&server).await;
        let create = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path(format!("/api/workspace/{WS}/page-view/{DOC}/database-view"))
                    .json_body(json!({
                        "parent_view_id": DOC, "database_id": DATABASE, "layout": layout,
                        "name": "View of Tasks", "embedded": true,
                    }));
                then.status(200).json_body(ok(json!({"view_id": NEW_VIEW})));
            })
            .await;
        let mut a = args(kind);
        a.db = Some(db_arg.into());
        let added = add_on(&server, &a).await;
        create.assert_async().await;
        assert_eq!(added.doc.blocks[&added.id].ty, ty, "{db_arg}");
        assert_eq!(
            added.doc.blocks[&added.id].data,
            json!({"parent_id": DOC, "view_id": NEW_VIEW, "view_ids": [NEW_VIEW], "database_id": DATABASE})
        );
    }
}

#[tokio::test]
async fn a_page_that_is_not_a_database_is_refused_and_nothing_is_pushed() {
    let server = MockServer::start_async().await;
    mock_folder_with_database(&server).await;
    let original = sample_doc(true);
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let mut a = args(Kind::LinkedGrid);
    a.db = Some("General/Notes".into());
    let err = slash::add(&ctx, &a)
        .await
        .expect_err("not a database")
        .to_string();
    assert!(err.contains("is not a database"), "{err}");
    assert!(bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_database_list_that_fails_is_reported_before_a_path_that_names_no_page() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(
                json!({"view_id": WS, "name": "Workspace", "children": []}),
            ));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database"));
            then.status(403)
                .json_body(json!({"code": 1013, "message": "not allowed"}));
        })
        .await;
    let original = sample_doc(true);
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let mut a = args(Kind::LinkedGrid);
    a.db = Some("General/Tasks".into());
    let err = slash::add(&ctx, &a)
        .await
        .expect_err("the database list fails");
    assert_eq!(err.status(), Some(403), "{err}");
    assert!(bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_wrong_command_sends_no_request() {
    let server = MockServer::start_async().await;
    let any = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(500);
        })
        .await;
    let ctx = ctx_for(&server).await;
    let mut a = args(Kind::Table);
    a.cols = Some(0);
    assert!(slash::add(&ctx, &a).await.is_err());
    assert!(slash::add(&ctx, &args(Kind::Bookmark)).await.is_err());
    let mut a = args(Kind::SubPage);
    a.path = "row:99999999-9999-9999-9999-999999999999".into();
    let err = slash::add(&ctx, &a)
        .await
        .expect_err("row body")
        .to_string();
    assert!(err.contains("cannot hold pages"), "{err}");
    assert_eq!(any.calls_async().await, 0);
}

#[tokio::test]
async fn a_missing_document_is_named_before_anything_is_created() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}"));
            then.status(404)
                .json_body(json!({"code": 1012, "message": "not found"}));
        })
        .await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/page-view"));
            then.status(200).json_body(ok(json!({"view_id": NEW_VIEW})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let err = slash::add(&ctx, &args(Kind::SubPage))
        .await
        .expect_err("no document")
        .to_string();
    assert!(err.contains("No document with id"), "{err}");
    assert_eq!(create.calls_async().await, 0);
}

#[tokio::test]
async fn smart_symbols_turn_arrows_and_dashes_into_the_characters_the_web_app_types() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::Text);
    a.text = Some("a -> b => c -- d `e -> f`".into());
    a.smart_symbols = true;
    let added = add_on(&server, &a).await;
    assert_eq!(
        added.doc.text_map[&added.id],
        vec![
            DeltaOp::plain("a → b ⇒ c — d "),
            DeltaOp::with_attributes("e -> f", attrs(json!({"code": true}))),
        ]
    );
}

#[tokio::test]
async fn without_smart_symbols_the_text_stays_as_written() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::Text);
    a.text = Some("a -> b => c -- d".into());
    let added = add_on(&server, &a).await;
    assert_eq!(
        added.doc.text_map[&added.id],
        vec![DeltaOp::plain("a -> b => c -- d")]
    );
}

#[test]
fn smart_symbols_leave_a_code_block_as_written() {
    let mut code = code_spec("a -> b", None);
    let mut columns =
        columns_with(2, &["x -> y".to_string(), "```\nz -> w\n```".to_string()]).unwrap();
    spec_with_typed_symbols(&mut code);
    spec_with_typed_symbols(&mut columns);
    assert_eq!(text_of(&code), vec![DeltaOp::plain("a -> b")]);
    assert_eq!(
        text_of(&columns.children[0].children[0]),
        vec![DeltaOp::plain("x → y")]
    );
    assert_eq!(
        text_of(&columns.children[1].children[0]),
        vec![DeltaOp::plain("z -> w")]
    );
}

#[test]
fn the_command_line_takes_smart_symbols() {
    assert!(
        parse(&["P", "paragraph", "a -> b", "--smart-symbols"])
            .unwrap()
            .smart_symbols
    );
    assert!(!parse(&["P", "paragraph", "a -> b"]).unwrap().smart_symbols);
}

fn mention_in(op: &DeltaOp) -> Value {
    op.attributes
        .as_ref()
        .and_then(|attributes| attributes.get("mention"))
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_date_can_carry_a_reminder_as_the_web_apps_date_picker_sets_it() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::Date);
    a.date = Some("2026-02-03T09:05".into());
    a.reminder = Some("oneHourBefore".into());
    let added = add_on(&server, &a).await;
    let mention = mention_in(&added.doc.text_map[&added.id][0]);
    assert_eq!(
        mention["date"],
        appf_core::mention::date_value("2026-02-03T09:05")
            .unwrap()
            .0
    );
    assert_eq!(mention["include_time"], true);
    assert_eq!(mention["reminder_option"], "oneHourBefore");
    let id = mention["reminder_id"].as_str().expect("a reminder id");
    assert_eq!(uuid::Uuid::parse_str(id).unwrap().to_string(), id);
}

#[test]
fn a_reminder_is_refused_when_it_is_unknown_or_needs_a_time_the_date_lacks() {
    for (date, reminder, want) in [
        ("2026-02-03", "oneHourBefore", "needs a time"),
        ("2026-02-03T09:00", "soon", "is not a reminder"),
    ] {
        let mut a = args(Kind::Date);
        a.date = Some(date.into());
        a.reminder = Some(reminder.into());
        let err = a.validate().expect_err(want).to_string();
        assert!(err.contains(want), "{err}");
    }
    let mut a = args(Kind::Date);
    a.date = Some("2026-02-03".into());
    a.reminder = Some("oneDayBefore".into());
    a.validate().expect("a whole-day reminder needs no time");
}

#[tokio::test]
async fn text_holds_mentions_and_formulas_anywhere_in_the_line() {
    let server = MockServer::start_async().await;
    let mut a = args(Kind::Text);
    a.text = Some(format!(
        "See @[Plan]({OTHER}) and @[x](https://example.com) for $a^2$, due @[x](date:2026-12-24)."
    ));
    let added = add_on(&server, &a).await;
    let text = &added.doc.text_map[&added.id];
    let inserts: Vec<&str> = text.iter().map(|op| op.insert.as_str()).collect();
    assert_eq!(
        inserts,
        ["See ", "@", " and ", "@", " for ", "$", ", due ", "@", "."]
    );
    assert_eq!(
        mention_in(&text[1]),
        json!({"type": "page", "page_id": OTHER})
    );
    assert_eq!(
        mention_in(&text[3]),
        json!({"type": "externalLink", "url": "https://example.com"})
    );
    assert_eq!(mention_in(&text[7])["date"], "2026-12-24T00:00:00.000");
}

#[test]
fn a_bad_mention_in_the_text_is_refused_before_anything_is_sent() {
    let mut a = args(Kind::Text);
    a.text = Some("Due @[x](date:2026-02-30x)".into());
    let err = a.validate().expect_err("a bad date").to_string();
    assert!(err.contains("is not a date"), "{err}");
}

const ADA: &str = "a2222222-2222-4222-8222-222222222222";
const PLAN: &str = "a5555555-5555-4555-8555-555555555555";

async fn mock_people_and_pages(server: &MockServer) {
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
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(json!({
                "view_id": WS, "name": "Workspace", "children": [
                    {"view_id": "a6666666-6666-4666-8666-666666666666", "name": "General", "children": [
                        {"view_id": PLAN, "name": "Plan", "children": []},
                        {"view_id": DOC, "name": "Doc", "children": []}
                    ]}
                ]
            })));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/user/profile");
            then.status(200).json_body(ok(json!({"uuid": ADA})));
        })
        .await;
}

fn mentions_in(doc: &Document) -> Vec<Value> {
    let mut found: Vec<Value> = doc
        .text_map
        .values()
        .flatten()
        .map(mention_in)
        .filter(|mention| !mention.is_null())
        .collect();
    found.sort_by_key(|mention| mention["type"].to_string());
    found
}

#[tokio::test]
async fn the_texts_of_columns_and_of_a_table_get_their_mentions_looked_up() {
    let server = MockServer::start_async().await;
    mock_people_and_pages(&server).await;
    let mut columns = args(Kind::Columns);
    columns.column_text = vec![
        "See @[P](General/Plan)".into(),
        "Ask @[A](person:ada@example.com)".into(),
    ];
    let added = add_on(&server, &columns).await;
    let found = mentions_in(&added.doc);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0], json!({"type": "page", "page_id": PLAN}));
    assert_eq!(found[1]["person_id"], ADA);
    assert_eq!(found[1]["page_id"], DOC);

    let server = MockServer::start_async().await;
    mock_people_and_pages(&server).await;
    let mut table = args(Kind::Table);
    table.text = Some("| A | B |\n| --- | --- |\n| @[P](General/Plan) | x |".into());
    let added = add_on(&server, &table).await;
    assert_eq!(
        mentions_in(&added.doc),
        [json!({"type": "page", "page_id": PLAN})]
    );
}

#[tokio::test]
async fn a_missing_page_or_member_in_a_column_or_a_table_is_refused_before_anything_is_written() {
    let mut cases = Vec::new();
    let mut columns = args(Kind::Columns);
    columns.column_text = vec!["a".into(), "See @[P](General/Gone)".into()];
    cases.push(columns);
    let mut table = args(Kind::Table);
    table.text = Some("| A |\n| --- |\n| @[B](person:bob@example.com) |".into());
    cases.push(table);
    for case in cases {
        let server = MockServer::start_async().await;
        mock_people_and_pages(&server).await;
        mock_collab_get(&server, &sample_doc(true)).await;
        let bodies = mock_web_update(&server).await;
        let ctx = ctx_for(&server).await;
        slash::add(&ctx, &case).await.expect_err("refused");
        assert!(bodies.lock().unwrap().is_empty());
    }
}

#[test]
fn a_bad_mention_in_a_column_or_a_table_is_refused_by_validate() {
    let mut columns = args(Kind::Columns);
    columns.column_text = vec!["a".into(), "Due @[x](date:2026-02-30x)".into()];
    let err = columns.validate().expect_err("a bad date").to_string();
    assert!(err.contains("is not a date"), "{err}");
    let mut table = args(Kind::Table);
    table.text = Some("| A |\n| --- |\n| @[x](date:soon) |".into());
    let err = table.validate().expect_err("a bad date").to_string();
    assert!(err.contains("is not a date"), "{err}");
}

#[tokio::test]
async fn a_failure_to_tell_the_server_after_the_block_is_added_is_a_warning() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/user/profile");
            then.status(200)
                .json_body(ok(json!({"uuid": "a1111111-1111-4111-8111-111111111111"})));
        })
        .await;
    mock_people_and_pages(&server).await;
    server
        .mock_async(|when, then| {
            when.method(PUT).path_includes("/page-mention");
            then.status(400)
                .json_body(json!({"code": 1, "message": "refused"}));
        })
        .await;
    let mut a = args(Kind::Text);
    a.text = Some("Ask @[A](person:ada@example.com)".into());
    let added = add_on(&server, &a).await;
    assert_eq!(added.pushes, 1);
    let warning = added.out["warning"].as_str().expect("a warning");
    assert!(warning.contains("The text is saved"), "{warning}");
}

#[tokio::test]
async fn a_callout_icon_that_is_not_one_emoji_is_refused_before_any_request() {
    let server = MockServer::start_async().await;
    let any = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(500);
        })
        .await;
    let ctx = ctx_for(&server).await;
    for icon in ["not an emoji at all", "text-flow-rows", ""] {
        let mut a = args(Kind::Callout);
        a.text = Some("Remember".into());
        a.icon = Some(icon.into());
        let err = slash::add(&ctx, &a)
            .await
            .expect_err("not an emoji")
            .to_string();
        assert!(err.contains("is not an emoji"), "{icon:?}: {err}");
        assert!(err.contains("--icon of a callout"), "{icon:?}: {err}");
        assert!(!err.contains("--file"), "{icon:?}: {err}");
    }
    assert_eq!(any.calls_async().await, 0);
}

#[test]
fn a_callout_takes_one_emoji_as_its_icon() {
    for icon in ["💡", "👍🏽", "🇨🇦"] {
        let mut a = args(Kind::Callout);
        a.icon = Some(icon.into());
        a.validate().unwrap_or_else(|err| panic!("{icon}: {err}"));
    }
}

#[tokio::test]
async fn a_bookmark_address_without_a_scheme_gets_https() {
    for (kind, preview) in [(Kind::Bookmark, "bookmark"), (Kind::Embed, "embed")] {
        for (given, stored) in [
            ("www.example.com", "https://www.example.com"),
            ("example.com/a/b?c=d", "https://example.com/a/b?c=d"),
            ("http://example.com/x", "http://example.com/x"),
        ] {
            let server = MockServer::start_async().await;
            let mut a = args(kind);
            a.url = vec![given.into()];
            a.validate().unwrap_or_else(|err| panic!("{given}: {err}"));
            let added = add_on(&server, &a).await;
            assert_eq!(
                added.doc.blocks[&added.id].data,
                json!({"url": stored, "preview_type": preview}),
                "{given}"
            );
            assert_eq!(added.out["data"]["url"], stored, "{given}");
        }
    }
}

#[test]
fn a_bookmark_refuses_text_that_is_no_address_and_does_not_mention_file() {
    for kind in [Kind::Bookmark, Kind::Embed] {
        for wrong in [
            "not a link",
            "localhost",
            "ftp://example.com/a",
            "https://",
            "a b.com",
        ] {
            let mut a = args(kind);
            a.url = vec![wrong.into()];
            let err = a.validate().expect_err(wrong).to_string();
            assert!(err.contains("is not a web address"), "{wrong}: {err}");
            assert!(!err.contains("--file"), "{wrong}: {err}");
        }
    }
}

#[test]
fn a_media_link_follows_the_web_address_rule_of_a_bookmark() {
    for kind in [Kind::Image, Kind::Video, Kind::File, Kind::Gallery] {
        let mut a = args(kind);
        a.url = vec!["HTTPS://example.com/a.png".into()];
        assert!(a.validate().is_ok(), "{kind:?}");
        for wrong in [
            "https://",
            "https:///a.png",
            "https://a b.png",
            "ftp://example.com/a",
        ] {
            let mut a = args(kind);
            a.url = vec![wrong.into()];
            let err = a.validate().expect_err(wrong).to_string();
            assert!(err.contains("not an http(s) link"), "{wrong}: {err}");
        }
    }
}
