use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use appf_core::collab::Document;
use appf_core::delta::DeltaOp;
use appf_doc::blank::blank_start;
use appf_doc::edit::dangling_ids;
use appf_doc::ops::{self, Source};
use appf_doc::slash::{self, AddArgs, Kind};
use clap::{Parser, ValueEnum};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, Transact};

mod common;
use common::*;

struct Start<'a> {
    id: &'a str,
    ty: &'a str,
    data: &'a str,
    text: &'a str,
    children: &'a [&'a str],
}

fn blank() -> Start<'static> {
    Start {
        id: FIRST,
        ty: "paragraph",
        data: "{}",
        text: "",
        children: &[],
    }
}

fn doc_with(top: &[Start<'_>]) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let cm = meta.insert(&mut txn, "children_map", empty_map());
    let tm = meta.insert(&mut txn, "text_map", empty_map());
    let block = |id: &str, ty: &str, parent: &str, data: &str, text: bool| {
        MapPrelim::from_iter(vec![
            ("id", In::from(id)),
            ("ty", In::from(ty)),
            ("parent", In::from(parent)),
            ("children", In::from(id)),
            ("data", In::from(data)),
            (
                "external_id",
                if text {
                    In::from(id)
                } else {
                    In::Any(Any::Null)
                },
            ),
            (
                "external_type",
                if text {
                    In::from("text")
                } else {
                    In::Any(Any::Null)
                },
            ),
        ])
    };
    blocks.insert(&mut txn, "page", block("page", "page", "", "{}", false));
    for start in top {
        blocks.insert(
            &mut txn,
            start.id,
            block(start.id, start.ty, "page", start.data, true),
        );
        tm.insert(&mut txn, start.id, TextPrelim::new(start.text));
        for kid in start.children {
            blocks.insert(
                &mut txn,
                *kid,
                block(kid, "paragraph", start.id, "{}", true),
            );
            tm.insert(&mut txn, *kid, TextPrelim::new("inside"));
            cm.insert(&mut txn, *kid, ArrayPrelim::from(Vec::<In>::new()));
        }
        let kids: Vec<In> = start.children.iter().map(|kid| In::from(*kid)).collect();
        cm.insert(&mut txn, start.id, ArrayPrelim::from(kids));
    }
    let ids: Vec<In> = top.iter().map(|start| In::from(start.id)).collect();
    cm.insert(&mut txn, "page", ArrayPrelim::from(ids));
    drop(txn);
    doc
}

#[test]
fn only_a_lone_empty_first_paragraph_counts_as_a_blank_start() {
    assert_eq!(
        blank_start(&doc_with(&[blank()]), DOC).unwrap().as_deref(),
        Some(FIRST)
    );
    assert_eq!(blank_start(&doc_with(&[]), DOC).unwrap(), None);
    let kept = [
        vec![Start {
            text: "words",
            ..blank()
        }],
        vec![Start {
            ty: "heading",
            data: "{\"level\":1}",
            ..blank()
        }],
        vec![Start {
            data: "{\"delta\":[{\"insert\":\"old form\"}]}",
            ..blank()
        }],
        vec![Start {
            children: &["kid"],
            ..blank()
        }],
        vec![
            blank(),
            Start {
                id: "second",
                ..blank()
            },
        ],
    ];
    for (n, top) in kept.iter().enumerate() {
        assert_eq!(blank_start(&doc_with(top), DOC).unwrap(), None, "case {n}");
    }
    let old_empty = [Start {
        data: "{\"delta\":[]}",
        ..blank()
    }];
    assert_eq!(
        blank_start(&doc_with(&old_empty), DOC).unwrap().as_deref(),
        Some(FIRST)
    );
}

#[test]
fn the_new_block_takes_the_place_of_the_blank_start() {
    let doc = doc_with(&[blank()]);
    let found = blank_start(&doc, DOC).unwrap();
    let spec = slash::text_spec(Kind::Heading1, "Title", false, None).unwrap();
    let (id, at) = slash::insert_tree(&doc, &spec, None).unwrap();
    assert_eq!(at, 1);
    assert_eq!(
        slash::drop_blank_start(&doc, found.as_deref(), at).unwrap(),
        0
    );
    let d = decoded(&doc);
    assert_eq!(d.children_map["page"], vec![id.clone()]);
    assert!(!d.blocks.contains_key(FIRST));
    assert!(!d.children_map.contains_key(FIRST));
    assert!(!d.text_map.contains_key(FIRST));
    assert_eq!(d.text_map[&id], vec![DeltaOp::plain("Title")]);
    assert!(dangling_ids(&d).is_empty());
    assert_eq!(slash::drop_blank_start(&doc, None, 3).unwrap(), 3);
}

async fn mock_doc(server: &MockServer, original: &Doc) -> Arc<Mutex<Vec<Value>>> {
    mock_collab_get(server, original).await;
    mock_web_update(server).await
}

fn after_push(original: &Doc, bodies: &Arc<Mutex<Vec<Value>>>) -> Document {
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1, "one web-update");
    decoded(&apply_pushed(original, &bodies[0]))
}

#[tokio::test]
async fn doc_add_on_a_new_page_leaves_no_empty_paragraph_above_the_block() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[blank()]);
    let bodies = mock_doc(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new(DOC, Kind::Table);
    a.text = Some("| a | b |\n|---|---|\n| 1 | 2 |".into());
    let out = slash::add(&ctx, &a).await.expect("doc add");
    assert_eq!(out["index"], 0);
    assert_eq!(out["replaced_empty_paragraph"], FIRST);
    let d = after_push(&original, &bodies);
    assert_eq!(
        d.children_map["page"],
        vec![out["block_id"].as_str().unwrap().to_string()]
    );
    assert!(!d.blocks.contains_key(FIRST));
    assert!(!d.text_map.contains_key(FIRST));
    assert!(dangling_ids(&d).is_empty());
}

#[tokio::test]
async fn doc_add_keeps_a_first_paragraph_that_has_text() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[Start {
        text: "Keep me",
        ..blank()
    }]);
    let bodies = mock_doc(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new(DOC, Kind::Text);
    a.text = Some("Second".into());
    let out = slash::add(&ctx, &a).await.expect("doc add");
    assert_eq!(out["index"], 1);
    assert_eq!(out.get("replaced_empty_paragraph"), None);
    let d = after_push(&original, &bodies);
    assert_eq!(
        d.children_map["page"],
        vec![
            FIRST.to_string(),
            out["block_id"].as_str().unwrap().to_string()
        ]
    );
    assert_eq!(d.text_map[FIRST], vec![DeltaOp::plain("Keep me")]);
}

#[tokio::test]
async fn an_image_on_a_new_page_also_takes_the_place_of_the_empty_paragraph() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[blank()]);
    let bodies = mock_doc(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let out = ops::insert_media(
        &ctx,
        DOC,
        "image",
        Source::Url("https://example.com/a.png"),
        ops::MediaOptions::default(),
    )
    .await
    .expect("doc image");
    assert_eq!(out["index"], 0);
    assert_eq!(out["replaced_empty_paragraph"], FIRST);
    let id = out["block_id"].as_str().unwrap().to_string();
    let d = after_push(&original, &bodies);
    assert_eq!(d.children_map["page"], vec![id.clone()]);
    assert_eq!(
        d.blocks[&id].data,
        json!({"url": "https://example.com/a.png", "align": "center", "image_type": 2})
    );
}

const LINK: &str = "https://example.com/a.png";

#[derive(Debug, Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: appf_doc::Cmd,
}

const COMMANDS: [&[&str]; 2] = [&["doc", "image", DOC], &["doc", "add", DOC, "image"]];

fn small_png(folder: &tempfile::TempDir) -> PathBuf {
    let file = folder.path().join("a.png");
    std::fs::write(
        &file,
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x50\0\0\0\x3c\x08\x06\0\0\0",
    )
    .unwrap();
    file
}

async fn image_made_by(command: &[&str], options: &[&str]) -> Value {
    let server = MockServer::start_async().await;
    let original = doc_with(&[Start {
        text: "Above",
        ..blank()
    }]);
    let bodies = mock_doc(&server, &original).await;
    server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/file_storage/{WS}/v1/blob/{DOC}"));
            then.status(200)
                .json_body(ok(json!({"file_id": "abc.png"})));
        })
        .await;
    let line = [&["appf"], command, options].concat();
    let cli = Cli::try_parse_from(line).unwrap_or_else(|error| panic!("{error}"));
    appf_doc::run(&ctx_for(&server).await, cli.cmd)
        .await
        .expect("the image is added");
    let after = after_push(&original, &bodies);
    let mut images = after.blocks.values().filter(|block| block.ty == "image");
    let mut data = images.next().expect("an image block").data.clone();
    assert!(images.next().is_none(), "one image block");
    let stored = server.url(format!("/api/file_storage/{WS}/v1/blob/{DOC}/abc.png"));
    if data["url"] == json!(stored) {
        data["url"] = json!("STORED");
    }
    data
}

#[tokio::test]
async fn an_uploaded_image_stores_no_width() {
    let folder = tempfile::tempdir().unwrap();
    let file = small_png(&folder);
    for command in COMMANDS {
        assert_eq!(
            image_made_by(command, &["--file", file.to_str().unwrap()]).await,
            json!({"url": "STORED", "align": "center", "image_type": 1}),
            "{command:?}"
        );
    }
}

#[tokio::test]
async fn an_uploaded_image_stores_the_width_that_was_asked_for() {
    let folder = tempfile::tempdir().unwrap();
    let file = small_png(&folder);
    for command in COMMANDS {
        let options = ["--file", file.to_str().unwrap(), "--width", "320"];
        assert_eq!(
            image_made_by(command, &options).await,
            json!({"url": "STORED", "align": "center", "image_type": 1, "width": 320}),
            "{command:?}"
        );
    }
}

#[tokio::test]
async fn a_linked_image_stores_the_width_that_was_asked_for() {
    for command in COMMANDS {
        assert_eq!(
            image_made_by(command, &["--url", LINK, "--width", "320"]).await,
            json!({"url": LINK, "align": "center", "image_type": 2, "width": 320}),
            "{command:?}"
        );
    }
}

#[tokio::test]
async fn an_image_width_with_decimals_is_kept() {
    for command in COMMANDS {
        assert_eq!(
            image_made_by(command, &["--url", LINK, "--width", "347.6484375"]).await,
            json!({"url": LINK, "align": "center", "image_type": 2, "width": 347.6484375}),
            "{command:?}"
        );
    }
}

#[tokio::test]
async fn a_whole_image_width_is_stored_as_an_integer() {
    for command in COMMANDS {
        let data = image_made_by(command, &["--url", LINK, "--width", "320.0"]).await;
        assert!(data["width"].is_u64(), "{command:?}: {data}");
        assert_eq!(data["width"], json!(320), "{command:?}");
    }
}

#[test]
fn an_image_width_of_zero_negative_or_text_is_refused() {
    for command in COMMANDS {
        for width in ["0", "-5", "-0.5", "wide", "320px", "", "inf", "NaN"] {
            let line = [&["appf"], command, &["--url", LINK, "--width", width]].concat();
            let error = Cli::try_parse_from(line)
                .expect_err("a refused width")
                .to_string();
            assert!(
                error.contains("--width <PIXELS>") && !error.contains("unexpected argument"),
                "{command:?} --width {width:?}: {error}"
            );
        }
    }
}

fn add_args(kind: Kind) -> AddArgs {
    let name = kind.name();
    let line = ["appf", "doc", "add", DOC, &name, "--width", "320"];
    match Cli::try_parse_from(line)
        .unwrap_or_else(|error| panic!("{error}"))
        .cmd
    {
        appf_doc::Cmd::Doc(appf_doc::DocCmd::Add(args)) => *args,
        other => panic!("not doc add: {other:?}"),
    }
}

#[test]
fn a_width_is_refused_by_every_kind_but_image() {
    for kind in Kind::value_variants() {
        let error = add_args(*kind)
            .validate()
            .expect_err("no link, no file")
            .to_string();
        let refused = format!("--width does not go with `{}`", kind.name());
        assert_eq!(
            error.contains(&refused),
            *kind != Kind::Image,
            "{kind:?}: {error}"
        );
    }
}

#[tokio::test]
async fn with_keep_empty_start_the_empty_first_paragraph_stays() {
    let commands: [&[&str]; 4] = [
        &["doc", "add", DOC, "heading1", "Project Overview"],
        &["doc", "add", DOC, "image", "--url", LINK],
        &["doc", "image", DOC, "--url", LINK],
        &["doc", "video", DOC, "--url", "https://example.com/v.mp4"],
    ];
    for command in commands {
        let server = MockServer::start_async().await;
        let original = doc_with(&[blank()]);
        let bodies = mock_doc(&server, &original).await;
        let line = [&["appf"], command, &["--keep-empty-start"]].concat();
        let cli = Cli::try_parse_from(line).unwrap_or_else(|error| panic!("{error}"));
        appf_doc::run(&ctx_for(&server).await, cli.cmd)
            .await
            .unwrap_or_else(|error| panic!("{command:?}: {error}"));
        let after = after_push(&original, &bodies);
        let top = &after.children_map["page"];
        assert_eq!(top.len(), 2, "{command:?}: {top:?}");
        assert_eq!(top[0], FIRST, "{command:?}");
        assert_eq!(after.blocks[FIRST].ty, "paragraph", "{command:?}");
    }
}

#[tokio::test]
async fn with_keep_empty_start_the_output_names_no_replaced_paragraph() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[blank()]);
    mock_doc(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new(DOC, Kind::Heading1);
    a.text = Some("Project Overview".into());
    a.keep_empty_start = true;
    let out = slash::add(&ctx, &a).await.expect("doc add");
    assert_eq!(out["index"], 1);
    assert!(out.get("replaced_empty_paragraph").is_none(), "{out}");
}

#[tokio::test]
async fn doc_add_keeps_an_empty_line_added_on_purpose() {
    let server = MockServer::start_async().await;
    let original = doc_with(&[Start {
        id: "added",
        ..blank()
    }]);
    let bodies = mock_doc(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let mut a = AddArgs::new(DOC, Kind::Text);
    a.text = Some(String::new());
    let out = slash::add(&ctx, &a).await.expect("doc add");
    assert_eq!(out["index"], 1);
    assert!(out.get("replaced_empty_paragraph").is_none(), "{out}");
    let top = &after_push(&original, &bodies).children_map["page"];
    assert_eq!(top, &["added", out["block_id"].as_str().unwrap()]);
}

#[tokio::test]
async fn a_media_kind_without_a_source_makes_the_empty_block_of_the_web_apps_menu() {
    for (kind, data) in [
        (Kind::Image, json!({"url": "", "align": "center"})),
        (Kind::Video, json!({"url": "", "align": "center"})),
        (Kind::Audio, json!({"url": "", "url_type": "network"})),
        (Kind::Pdf, json!({})),
        (Kind::File, json!({})),
    ] {
        let server = MockServer::start_async().await;
        let original = doc_with(&[blank()]);
        let bodies = mock_doc(&server, &original).await;
        let ctx = ctx_for(&server).await;
        let out = slash::add(&ctx, &AddArgs::new(DOC, kind))
            .await
            .unwrap_or_else(|error| panic!("{kind:?}: {error}"));
        assert_eq!(out["replaced_empty_paragraph"], FIRST, "{kind:?}");
        let after = after_push(&original, &bodies);
        let block = &after.blocks[out["block_id"].as_str().unwrap()];
        assert_eq!(block.ty, kind.name());
        assert_eq!(block.data, data, "{kind:?}");
        assert!(block.external_id.is_none(), "{kind:?}");
    }
}

#[test]
fn an_empty_media_block_takes_no_name_and_no_width() {
    let mut image = AddArgs::new(DOC, Kind::Image);
    image.width = Some(320.0);
    let mut pdf = AddArgs::new(DOC, Kind::Pdf);
    pdf.name = Some("Report".into());
    for (args, option) in [(image, "--width"), (pdf, "--name")] {
        let refusal = args.validate().unwrap_err().to_string();
        assert!(refusal.contains(option), "{refusal}");
        assert!(
            refusal.contains("needs --url LINK or --file LOCAL"),
            "{refusal}"
        );
    }
}
