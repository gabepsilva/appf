use std::collections::HashMap;

use appf_core::collab::Document;
use appf_core::delta::DeltaOp;
use appf_doc::actions::{
    self, align_block, block_link, callout_text_colour, colour_block, colour_of_marks, colour_text,
    duplicate_block, resize_image, turn_into, web_app_origin, Align, CalloutTextColour, Colour,
    ImageWidth, Layer, TurnKind, SWATCHES,
};
use appf_doc::edit::{all_blocks, dangling_ids, insert_media_block, top_level_blocks};
use appf_doc::modify;
use httpmock::prelude::*;
use serde_json::{json, Map as JsonMap, Value};
use yrs::types::text::TextPrelim;
use yrs::types::Attrs;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, Out, Text, Transact};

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

const SAMPLE: [(&str, &str, &str, &str, Option<&str>); 10] = [
    (
        "para",
        "paragraph",
        "page",
        r#"{"align":"left"}"#,
        Some("Red word here"),
    ),
    ("head", "heading", "page", r#"{"level":2}"#, Some("Title")),
    ("list", "bulleted_list", "page", "{}", Some("Fruit")),
    ("apple", "bulleted_list", "list", "{}", Some("Apple")),
    ("seed", "bulleted_list", "apple", "{}", Some("Seed")),
    ("pear", "bulleted_list", "list", "{}", Some("Pear")),
    (
        "code",
        "code",
        "page",
        r#"{"language":"rust"}"#,
        Some("let a = 1;"),
    ),
    (
        "note",
        "callout",
        "page",
        r#"{"bgColor":"appflowy_them_color_tint13"}"#,
        Some("Note"),
    ),
    (
        "pic",
        "image",
        "page",
        r#"{"url":"https://example.com/a.png"}"#,
        None,
    ),
    ("sub", "sub_page", "page", r#"{"view_id":"x"}"#, None),
];

fn kids_of(id: &str) -> Vec<&'static str> {
    match id {
        "page" => vec!["para", "head", "list", "code", "note", "pic", "sub"],
        "list" => vec!["apple", "pear"],
        "apple" => vec!["seed"],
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
    for (id, ty, parent, data, text) in SAMPLE {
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

fn attrs(pairs: &[(&str, &str)]) -> JsonMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), Value::from(*v)))
        .collect()
}

fn assert_whole(document: &Document) {
    assert!(dangling_ids(document).is_empty());
    assert_eq!(all_blocks(document).len() + 1, document.blocks.len());
    assert_eq!(document.children_map.len(), document.blocks.len());
}

fn refused<T: std::fmt::Debug>(
    doc: &Doc,
    run: impl FnOnce(&Doc) -> appf_core::Result<T>,
) -> String {
    let before = full_state(doc);
    let message = run(doc).unwrap_err().to_string();
    assert_eq!(
        full_state(doc),
        before,
        "a refusal must leave the document as it was"
    );
    assert!(message.contains("Nothing was changed."), "{message}");
    message
}

fn colour(name: &str) -> Colour {
    name.parse().unwrap()
}

fn callout_colour(name: &str) -> CalloutTextColour {
    name.parse().unwrap()
}

#[test]
fn the_colour_names_are_the_fifteen_of_the_web_app() {
    let names: Vec<&str> = SWATCHES.iter().map(|s| s.name).collect();
    assert_eq!(
        names,
        [
            "mauve", "lavender", "lilac", "mallow", "camellia", "rose", "papaya", "mango", "lemon",
            "olive", "grass", "jade", "azure", "iron"
        ]
    );
    assert_eq!(colour("default"), Colour::Default);
    assert_eq!(colour("Rose"), Colour::Named("rose"));
    assert_eq!(
        colour("#FF8800"),
        Colour::Custom {
            rgb: "ff8800".into(),
            alpha: None
        }
    );
    assert_eq!(
        colour("#ff880080"),
        Colour::Custom {
            rgb: "ff8800".into(),
            alpha: Some("80".into())
        }
    );
    let err = "red".parse::<Colour>().unwrap_err();
    assert!(err.contains("rose") && err.contains("#RRGGBB"), "{err}");
    assert!("#ff88".parse::<Colour>().is_err());
}

#[test]
fn text_colour_rose_writes_the_web_apps_value_and_token_on_the_whole_text() {
    let doc = sample_doc();
    let done = colour_text(&doc, "para", Layer::Text, &colour("rose"), None).unwrap();
    assert_eq!((done.ty.as_str(), done.spans), ("paragraph", 1));
    let after = decoded(&doc);
    assert_eq!(
        text_of(&after, "para"),
        vec![DeltaOp::with_attributes(
            "Red word here",
            attrs(&[("font_color", "#cc4e4e"), ("af_text_color", "text-color-1")])
        )]
    );
}

#[test]
fn match_colours_only_the_matching_text_each_place_it_is() {
    let doc = sample_doc();
    let done = colour_text(&doc, "para", Layer::Text, &colour("azure"), Some("e")).unwrap();
    assert_eq!(done.spans, 3);
    let blue = attrs(&[
        ("font_color", "#0877cc"),
        ("af_text_color", "text-color-12"),
    ]);
    let after = text_of(&decoded(&doc), "para");
    let coloured: Vec<&str> = after
        .iter()
        .filter(|op| op.attributes.as_ref() == Some(&blue))
        .map(|op| op.insert.as_str())
        .collect();
    assert_eq!(coloured, ["e", "e", "e"]);
    let text: String = after.iter().map(|op| op.insert.as_str()).collect();
    assert_eq!(text, "Red word here");
}

#[test]
fn text_background_writes_bg_color_and_its_token() {
    let doc = sample_doc();
    colour_text(
        &doc,
        "para",
        Layer::Background,
        &colour("rose"),
        Some("word"),
    )
    .unwrap();
    assert_eq!(
        text_of(&decoded(&doc), "para"),
        vec![
            DeltaOp::plain("Red "),
            DeltaOp::with_attributes(
                "word",
                attrs(&[
                    ("bg_color", "#fad9d9"),
                    ("af_background_color", "bg-color-1")
                ])
            ),
            DeltaOp::plain(" here"),
        ]
    );
}

#[test]
fn a_custom_colour_is_stored_as_argb_without_a_token_and_default_removes_the_colour() {
    let doc = sample_doc();
    colour_text(&doc, "para", Layer::Text, &colour("rose"), None).unwrap();
    colour_text(&doc, "para", Layer::Text, &colour("#00ff00"), Some("Red")).unwrap();
    let after = text_of(&decoded(&doc), "para");
    assert_eq!(
        after[0],
        DeltaOp::with_attributes("Red", attrs(&[("font_color", "0xff00ff00")]))
    );
    colour_text(&doc, "para", Layer::Text, &Colour::Default, None).unwrap();
    assert_eq!(
        text_of(&decoded(&doc), "para"),
        vec![DeltaOp::plain("Red word here")]
    );
}

#[test]
fn a_custom_colour_gets_the_opacity_of_the_web_apps_picker_text_full_background_99() {
    let doc = sample_doc();
    colour_text(
        &doc,
        "para",
        Layer::Background,
        &colour("#00FF00"),
        Some("Red"),
    )
    .unwrap();
    colour_text(&doc, "para", Layer::Text, &colour("#00ff00"), Some("word")).unwrap();
    colour_text(
        &doc,
        "para",
        Layer::Background,
        &colour("#00ff0040"),
        Some("here"),
    )
    .unwrap();
    let after = text_of(&decoded(&doc), "para");
    assert_eq!(
        after[0],
        DeltaOp::with_attributes("Red", attrs(&[("bg_color", "0x9900ff00")]))
    );
    assert_eq!(
        after[2],
        DeltaOp::with_attributes("word", attrs(&[("font_color", "0xff00ff00")]))
    );
    assert_eq!(
        after[4],
        DeltaOp::with_attributes("here", attrs(&[("bg_color", "0x4000ff00")]))
    );
}

#[test]
fn text_colour_works_in_a_code_block_as_in_the_web_app() {
    let doc = sample_doc();
    colour_text(&doc, "code", Layer::Text, &colour("jade"), Some("let")).unwrap();
    assert_eq!(text_of(&decoded(&doc), "code")[0].insert, "let");
}

#[test]
fn text_colour_is_refused_for_a_block_without_text_or_a_match_that_is_not_there() {
    let doc = sample_doc();
    let m = refused(&doc, |d| {
        colour_text(d, "pic", Layer::Text, &colour("rose"), None)
    });
    assert!(m.contains("image block") && m.contains("no text"), "{m}");
    let m = refused(&doc, |d| {
        colour_text(d, "para", Layer::Text, &colour("rose"), Some("blue"))
    });
    assert!(m.contains("does not hold 'blue'"), "{m}");
    let m = refused(&doc, |d| {
        colour_text(d, "nope", Layer::Text, &colour("rose"), None)
    });
    assert!(m.contains("not in this document"), "{m}");
}

#[test]
fn align_writes_align_into_the_block_data_and_keeps_the_rest() {
    let doc = sample_doc();
    let done = align_block(&doc, "head", Align::Center).unwrap();
    assert!(done.changed);
    let after = decoded(&doc);
    assert_eq!(
        after.blocks["head"].data,
        json!({"level": 2, "align": "center"})
    );
    assert_eq!(text_of(&after, "head"), vec![DeltaOp::plain("Title")]);
    align_block(&doc, "para", Align::Right).unwrap();
    assert_eq!(decoded(&doc).blocks["para"].data, json!({"align": "right"}));
    assert!(!align_block(&doc, "para", Align::Right).unwrap().changed);
}

#[test]
fn align_is_refused_where_the_web_app_has_no_align() {
    let doc = sample_doc();
    let m = refused(&doc, |d| align_block(d, "code", Align::Center));
    assert!(m.contains("code block"), "{m}");
    refused(&doc, |d| align_block(d, "sub", Align::Center));
    refused(&doc, |d| align_block(d, "page", Align::Center));
}

#[test]
fn align_writes_align_into_an_image_block() {
    let doc = sample_doc();
    assert!(align_block(&doc, "pic", Align::Left).unwrap().changed);
    assert_eq!(
        decoded(&doc).blocks["pic"].data,
        json!({"url": "https://example.com/a.png", "align": "left"})
    );
}

#[test]
fn align_writes_align_into_a_video_block() {
    let doc = sample_doc();
    let (video, _) = insert_media_block(
        &doc,
        "video",
        &json!({"url": "https://example.com/v.mp4"}),
        None,
    )
    .unwrap();
    assert!(align_block(&doc, &video, Align::Right).unwrap().changed);
    assert_eq!(
        decoded(&doc).blocks[&video].data,
        json!({"url": "https://example.com/v.mp4", "align": "right"})
    );
}

#[test]
fn align_writes_align_into_a_pdf_block() {
    let doc = sample_doc();
    let (pdf, _) = insert_media_block(
        &doc,
        "pdf",
        &json!({"url": "https://example.com/a.pdf"}),
        None,
    )
    .unwrap();
    assert!(align_block(&doc, &pdf, Align::Left).unwrap().changed);
    assert_eq!(
        decoded(&doc).blocks[&pdf].data,
        json!({"url": "https://example.com/a.pdf", "align": "left"})
    );
}

#[test]
fn block_background_writes_the_tint_of_the_web_app() {
    let doc = sample_doc();
    colour_block(&doc, "para", &colour("rose")).unwrap();
    assert_eq!(
        decoded(&doc).blocks["para"].data,
        json!({"align": "left", "bgColor": "appflowy_them_color_tint13"})
    );
    colour_block(&doc, "head", &colour("lilac")).unwrap();
    assert_eq!(
        decoded(&doc).blocks["head"].data["bgColor"],
        "appflowy_them_color_tint2"
    );
    colour_block(&doc, "para", &Colour::Default).unwrap();
    assert_eq!(decoded(&doc).blocks["para"].data["bgColor"], Value::Null);
    assert!(
        !colour_block(&doc, "list", &Colour::Default)
            .unwrap()
            .changed
    );
}

#[test]
fn every_named_colour_maps_to_its_own_tint() {
    let tints: std::collections::HashSet<u8> = SWATCHES.iter().map(|s| s.tint).collect();
    assert_eq!(tints.len(), 14);
    assert!(tints.iter().all(|t| (1..=14).contains(t)));
}

#[test]
fn a_callout_has_no_iron_and_its_default_is_the_grey_tint() {
    let doc = sample_doc();
    let m = refused(&doc, |d| colour_block(d, "note", &colour("iron")));
    assert!(m.contains("Iron"), "{m}");
    colour_block(&doc, "note", &Colour::Default).unwrap();
    assert_eq!(
        decoded(&doc).blocks["note"].data["bgColor"],
        "appflowy_them_color_tint10"
    );
}

#[test]
fn block_background_is_refused_for_a_custom_colour_and_a_block_without_one() {
    let doc = sample_doc();
    let m = refused(&doc, |d| colour_block(d, "para", &colour("#123456")));
    assert!(m.contains("by name"), "{m}");
    refused(&doc, |d| colour_block(d, "code", &colour("rose")));
    refused(&doc, |d| colour_block(d, "pic", &colour("rose")));
}

#[test]
fn a_block_row_shows_each_run_with_its_marks_and_its_colour_as_the_colour_commands_take_it() {
    let doc = sample_doc();
    colour_text(&doc, "para", Layer::Text, &colour("rose"), Some("Red")).unwrap();
    colour_text(
        &doc,
        "para",
        Layer::Background,
        &colour("#9e9e9e"),
        Some("word"),
    )
    .unwrap();
    let document = decoded(&doc);
    let wanted = json!([
        {
            "insert": "Red",
            "attributes": {"font_color": "#cc4e4e", "af_text_color": "text-color-1"},
            "text_color": "rose",
        },
        {"insert": " "},
        {
            "insert": "word",
            "attributes": {"bg_color": "0x999e9e9e"},
            "text_background": "#9e9e9e",
        },
        {"insert": " here"},
    ]);
    let nested = all_blocks(&document);
    let row = nested.iter().find(|r| r.id == "para").unwrap();
    assert_eq!(actions::runs(&row.text), wanted);
    let top = top_level_blocks(&document);
    assert_eq!(actions::runs(&top[0].text), wanted);
    let image = nested.iter().find(|r| r.id == "pic").unwrap();
    assert!(image.text.is_empty());
}

#[test]
fn every_colour_a_colour_command_writes_reads_back_as_the_same_colour() {
    let mut colours: Vec<Colour> = SWATCHES.iter().map(|s| Colour::Named(s.name)).collect();
    colours.extend(["#9e9e9e", "#9e9e9e80", "#32a852ff", "#32a85299"].map(colour));
    for layer in [Layer::Text, Layer::Background] {
        for wanted in &colours {
            let doc = sample_doc();
            colour_text(&doc, "para", layer, wanted, None).unwrap();
            let marks = text_of(&decoded(&doc), "para")[0]
                .attributes
                .clone()
                .unwrap();
            let read = colour_of_marks(layer, &marks).unwrap();
            let again = sample_doc();
            colour_text(&again, "para", layer, &read, None).unwrap();
            assert_eq!(
                text_of(&decoded(&again), "para"),
                text_of(&decoded(&doc), "para"),
                "{wanted} read back as {read}"
            );
        }
    }
}

#[test]
fn a_colour_no_colour_command_can_write_has_no_name() {
    let foreign = [
        attrs(&[("font_color", "rgb(1, 2, 3)")]),
        attrs(&[("font_color", "#cc4e4e")]),
        attrs(&[("font_color", "0xff00")]),
        attrs(&[
            ("font_color", "#cc4e4e"),
            ("af_text_color", "text-color-99"),
        ]),
        attrs(&[("bg_color", "#fad9d9")]),
    ];
    for marks in foreign {
        assert_eq!(colour_of_marks(Layer::Text, &marks), None, "{marks:?}");
    }
    assert_eq!(
        colour_of_marks(Layer::Text, &attrs(&[("font_color", "0xFF9E9E9E")])),
        Some(colour("#9e9e9e"))
    );
}

#[tokio::test]
async fn doc_blocks_json_holds_the_runs_of_a_block_with_text_and_none_for_an_image() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    colour_text(&original, "para", Layer::Text, &colour("jade"), None).unwrap();
    mock_collab_get(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let wanted = json!([{
        "insert": "Red word here",
        "attributes": {"font_color": "#1c9963", "af_text_color": "text-color-10"},
        "text_color": "jade",
    }]);
    for listed in [
        modify::blocks_all(&ctx, DOC).await.unwrap(),
        appf_doc::ops::blocks(&ctx, DOC).await.unwrap(),
    ] {
        let blocks = listed["blocks"].as_array().unwrap();
        let of = |id: &str| blocks.iter().find(|b| b["id"] == id).unwrap();
        assert_eq!(of("para")["text"], wanted);
        assert_eq!(of("head")["text"], json!([{"insert": "Title"}]));
        assert_eq!(of("pic").get("text"), None);
    }
}

#[test]
fn image_width_writes_the_width_into_an_image_that_exists_and_keeps_the_rest() {
    let doc = sample_doc();
    align_block(&doc, "pic", Align::Left).unwrap();
    assert!(
        resize_image(&doc, "pic", "347.6484375".parse().unwrap())
            .unwrap()
            .changed
    );
    assert_eq!(
        decoded(&doc).blocks["pic"].data,
        json!({"url": "https://example.com/a.png", "align": "left", "width": 347.6484375})
    );
    resize_image(&doc, "pic", "300".parse().unwrap()).unwrap();
    assert_eq!(decoded(&doc).blocks["pic"].data["width"], json!(300));
    assert!(
        !resize_image(&doc, "pic", ImageWidth::Pixels(300.0))
            .unwrap()
            .changed
    );
}

#[test]
fn image_width_default_takes_the_width_away_and_an_unsized_image_stays_as_it_is() {
    let doc = sample_doc();
    assert!(!resize_image(&doc, "pic", ImageWidth::Fill).unwrap().changed);
    resize_image(&doc, "pic", ImageWidth::Pixels(300.0)).unwrap();
    assert!(
        resize_image(&doc, "pic", "default".parse().unwrap())
            .unwrap()
            .changed
    );
    assert_eq!(
        decoded(&doc).blocks["pic"].data,
        json!({"url": "https://example.com/a.png"})
    );
}

#[test]
fn image_width_drops_a_stored_height_as_the_web_apps_resize_does() {
    let doc = sample_doc();
    let (tall, _) = insert_media_block(
        &doc,
        "image",
        &json!({"url": "https://example.com/b.png", "width": 500, "height": 900}),
        None,
    )
    .unwrap();
    resize_image(&doc, &tall, ImageWidth::Pixels(250.0)).unwrap();
    assert_eq!(
        decoded(&doc).blocks[&tall].data,
        json!({"url": "https://example.com/b.png", "width": 250})
    );
}

#[test]
fn image_width_is_refused_for_a_block_that_is_no_image_and_a_width_that_is_no_width() {
    let doc = sample_doc();
    let m = refused(&doc, |d| resize_image(d, "para", ImageWidth::Pixels(300.0)));
    assert!(m.contains("image"), "{m}");
    refused(&doc, |d| resize_image(d, "page", ImageWidth::Pixels(300.0)));
    for bad in ["0", "-5", "wide", "NaN", "inf"] {
        assert!(bad.parse::<ImageWidth>().is_err(), "{bad}");
    }
}

#[test]
fn callout_text_colour_writes_text_color_as_the_web_apps_callout_menu_and_keeps_the_background() {
    let doc = sample_doc();
    assert!(
        callout_text_colour(&doc, "note", &callout_colour("jade"))
            .unwrap()
            .changed
    );
    assert_eq!(
        decoded(&doc).blocks["note"].data,
        json!({
            "bgColor": "appflowy_them_color_tint13",
            "textColor": "appflowy_them_color_tint8",
        })
    );
    assert!(
        !callout_text_colour(&doc, "note", &callout_colour("jade"))
            .unwrap()
            .changed
    );
    assert!(text_of(&decoded(&doc), "note")[0].attributes.is_none());
}

#[test]
fn callout_text_colour_default_is_the_grey_tint_the_web_apps_default_writes() {
    let doc = sample_doc();
    callout_text_colour(&doc, "note", &callout_colour("olive")).unwrap();
    callout_text_colour(&doc, "note", &callout_colour("default")).unwrap();
    assert_eq!(
        decoded(&doc).blocks["note"].data["textColor"],
        "appflowy_them_color_tint10"
    );
}

#[test]
fn a_colour_a_callout_does_not_take_as_its_text_colour_is_refused_with_the_colours_it_takes() {
    for bad in ["purple", "iron", "Iron", "#123456", "#12345678"] {
        let m = bad.parse::<CalloutTextColour>().expect_err(bad);
        assert_eq!(
            m,
            format!(
                "'{bad}' is not a text colour of a callout. Give one of default, mauve, lavender, \
                 lilac, mallow, camellia, rose, papaya, mango, lemon, olive, grass, jade, azure"
            )
        );
    }
}

#[test]
fn callout_text_colour_is_refused_for_a_block_that_is_no_callout() {
    let doc = sample_doc();
    let m = refused(&doc, |d| {
        callout_text_colour(d, "para", &callout_colour("jade"))
    });
    assert!(m.contains("callout"), "{m}");
}

#[test]
fn duplicate_puts_a_copy_with_its_children_right_below_the_block() {
    let doc = sample_doc();
    let done = duplicate_block(&doc, "list").unwrap();
    assert_eq!((done.parent.as_str(), done.index), ("page", 3));
    let ids: HashMap<String, String> = done.ids.iter().cloned().collect();
    assert_eq!(ids.len(), 4);
    let after = decoded(&doc);
    assert_whole(&after);
    let copy = &done.block_id;
    assert_eq!(
        kids(&after, "page")[2..4],
        ["list".to_string(), copy.clone()]
    );
    assert_eq!(
        kids(&after, copy),
        vec![ids["apple"].clone(), ids["pear"].clone()]
    );
    assert_eq!(kids(&after, &ids["apple"]), vec![ids["seed"].clone()]);
    assert_eq!(
        kids(&after, "list"),
        vec!["apple".to_string(), "pear".to_string()]
    );
    assert_eq!(text_of(&after, copy), vec![DeltaOp::plain("Fruit")]);
    assert_eq!(text_of(&after, &ids["seed"]), vec![DeltaOp::plain("Seed")]);
    assert_eq!(after.blocks[copy].ty, "bulleted_list");
}

#[test]
fn duplicate_keeps_the_data_and_the_marks_but_not_the_comment_ids() {
    let doc = sample_doc();
    colour_text(&doc, "para", Layer::Text, &colour("rose"), Some("word")).unwrap();
    {
        let root = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(document)) = root.get(&txn, "document") else {
            panic!()
        };
        let Some(Out::YMap(meta)) = document.get(&txn, "meta") else {
            panic!()
        };
        let Some(Out::YMap(texts)) = meta.get(&txn, "text_map") else {
            panic!()
        };
        let Some(Out::YText(text)) = texts.get(&txn, "t-para") else {
            panic!()
        };
        let comment: Attrs = [("comment-ids".into(), Any::from("c1"))]
            .into_iter()
            .collect();
        text.format(&mut txn, 0, 3, comment);
    }
    let done = duplicate_block(&doc, "para").unwrap();
    let after = decoded(&doc);
    assert_eq!(after.blocks[&done.block_id].data, json!({"align": "left"}));
    let copy = text_of(&after, &done.block_id);
    assert_eq!(copy[0], DeltaOp::plain("Red "));
    assert_eq!(
        copy[1],
        DeltaOp::with_attributes(
            "word",
            attrs(&[("font_color", "#cc4e4e"), ("af_text_color", "text-color-1")])
        )
    );
    assert!(text_of(&after, "para")[0]
        .attributes
        .as_ref()
        .is_some_and(|a| a.contains_key("comment-ids")));
}

#[test]
fn duplicate_is_refused_for_the_page_and_a_sub_page() {
    let doc = sample_doc();
    let m = refused(&doc, |d| duplicate_block(d, "page"));
    assert!(m.contains("appf page duplicate"), "{m}");
    let m = refused(&doc, |d| duplicate_block(d, "sub"));
    assert!(m.contains("sub_page"), "{m}");
}

#[test]
fn turn_into_heading_keeps_the_id_and_the_text_and_sets_the_web_apps_data() {
    let doc = sample_doc();
    let done = turn_into(&doc, "para", TurnKind::Heading1).unwrap();
    assert!(done.changed);
    assert_eq!(done.block_id, "para");
    let after = decoded(&doc);
    assert_eq!(after.blocks["para"].ty, "heading");
    assert_eq!(after.blocks["para"].data, json!({"level": 1}));
    assert_eq!(
        text_of(&after, "para"),
        vec![DeltaOp::plain("Red word here")]
    );
}

#[test]
fn turn_into_writes_the_data_of_each_kind_of_the_web_app() {
    for (kind, ty, data) in [
        (TurnKind::Text, "paragraph", json!({})),
        (TurnKind::Heading3, "heading", json!({"level": 3})),
        (TurnKind::Todo, "todo_list", json!({"checked": false})),
        (
            TurnKind::ToggleList,
            "toggle_list",
            json!({"collapsed": false}),
        ),
        (TurnKind::Quote, "quote", json!({})),
        (TurnKind::NumberedList, "numbered_list", json!({})),
        (
            TurnKind::Callout,
            "callout",
            json!({"icon": actions::CALLOUT_DATA_ICON, "icon_type": "icon", "version": 1}),
        ),
        (TurnKind::Code, "code", json!({"language": "plaintext"})),
    ] {
        let doc = sample_doc();
        turn_into(&doc, "head", kind).unwrap();
        let after = decoded(&doc);
        assert_eq!(after.blocks["head"].ty, ty);
        assert_eq!(after.blocks["head"].data, data, "{kind:?}");
    }
}

#[test]
fn turn_into_a_kind_that_holds_blocks_keeps_the_children_inside() {
    let doc = sample_doc();
    let done = turn_into(&doc, "list", TurnKind::ToggleList).unwrap();
    assert_eq!(done.block_id, "list");
    let after = decoded(&doc);
    assert_eq!(after.blocks["list"].ty, "toggle_list");
    assert_eq!(
        kids(&after, "list"),
        vec!["apple".to_string(), "pear".to_string()]
    );
}

#[test]
fn turn_into_a_heading_lifts_the_children_out_after_it_as_the_web_app_does() {
    let doc = sample_doc();
    let done = turn_into(&doc, "list", TurnKind::Heading2).unwrap();
    let ids: HashMap<String, String> = done.ids.iter().cloned().collect();
    assert_ne!(done.block_id, "list");
    let after = decoded(&doc);
    assert_whole(&after);
    assert!(!after.blocks.contains_key("list") && !after.blocks.contains_key("apple"));
    assert_eq!(
        kids(&after, "page")[2..5],
        [
            done.block_id.clone(),
            ids["apple"].clone(),
            ids["pear"].clone()
        ]
    );
    assert_eq!(kids(&after, &ids["apple"]), vec![ids["seed"].clone()]);
    assert_eq!(after.blocks[&done.block_id].ty, "heading");
    assert_eq!(after.blocks[&done.block_id].data, json!({"level": 2}));
    assert_eq!(
        text_of(&after, &done.block_id),
        vec![DeltaOp::plain("Fruit")]
    );
    assert!(kids(&after, &done.block_id).is_empty());
}

#[test]
fn turn_into_the_same_kind_changes_nothing_and_other_blocks_are_refused() {
    let doc = sample_doc();
    let before = full_state(&doc);
    assert!(!turn_into(&doc, "head", TurnKind::Heading2).unwrap().changed);
    assert_eq!(full_state(&doc), before);
    let m = refused(&doc, |d| turn_into(d, "pic", TurnKind::Text));
    assert!(m.contains("image block"), "{m}");
    refused(&doc, |d| turn_into(d, "page", TurnKind::Text));
}

#[test]
fn the_link_to_a_block_is_the_web_apps_address_with_block_id() {
    assert_eq!(
        block_link("https://appflowy.example.com/", "w-1", "v-2", "AbC_d-9"),
        "https://appflowy.example.com/app/w-1/v-2?blockId=AbC_d-9"
    );
    assert_eq!(
        web_app_origin("https://beta.appflowy.cloud"),
        "https://appflowy.com"
    );
    assert_eq!(
        block_link("https://example.com", "w", "v", "a b"),
        "https://example.com/app/w/v?blockId=a%20b"
    );
}

#[tokio::test]
async fn link_prints_the_address_of_a_block_of_the_page() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let ctx = ctx_for(&server).await;
    let out = actions::link(&ctx, DOC, "para").await.unwrap();
    assert_eq!(
        out["link"],
        format!("{}/app/{WS}/{DOC}?blockId=para", server.base_url())
    );
    let err = actions::link(&ctx, DOC, "nope").await.unwrap_err();
    assert!(err.to_string().contains("not in this document"), "{err}");
    let err = actions::link(&ctx, &format!("row:{DOC}"), "para")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("database row"), "{err}");
}

#[tokio::test]
async fn text_colour_and_duplicate_push_one_update_each() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let out = actions::text_colour(
        &ctx,
        DOC,
        "para",
        Layer::Text,
        &colour("rose"),
        Some("word"),
    )
    .await
    .unwrap();
    assert_eq!(out["spans"], 1);
    let pushed = apply_pushed(&original, &bodies.lock().unwrap()[0]);
    assert_eq!(text_of(&decoded(&pushed), "para")[1].insert, "word");
    let out = actions::duplicate(&ctx, DOC, "head").await.unwrap();
    let copy = out["block_id"].as_str().unwrap().to_string();
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2);
    let pushed = apply_pushed(&original, &bodies[1]);
    assert_eq!(
        kids(&decoded(&pushed), "page")[1..3],
        ["head".to_string(), copy]
    );
}

#[tokio::test]
async fn an_unchanged_align_sends_no_update() {
    let server = MockServer::start_async().await;
    let original = sample_doc();
    mock_collab_get(&server, &original).await;
    let bodies = mock_web_update(&server).await;
    let ctx = ctx_for(&server).await;
    let out = actions::align(&ctx, DOC, "para", Align::Left)
        .await
        .unwrap();
    assert_eq!(out["changed"], false);
    assert!(bodies.lock().unwrap().is_empty());
}
