use std::borrow::Cow;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use appf_core::collab::{decode_document, BlockEntry, Document, IN_THE_APP, MAX_DOC_STATE_BYTES};
use appf_core::collab_edit::fetch_collab_doc;
use appf_core::markdown::{parse_markdown_to_blocks, parse_rich_text};
use appf_core::output::{table_lines, term_safe, term_safe_line};
use appf_core::render::{document_to_markdown, sanitize_filename};
use appf_core::AppFlowyClient;
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::{Array, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, Transact};

const WS: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const NESTING_ERROR: &str = "nested deeper than 128 levels";

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

fn cyclic_collab() -> Vec<u8> {
    let doc = Doc::new();
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = data.insert(&mut txn, "document", MapPrelim::default());
    document.insert(&mut txn, "page_id", "root");
    let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
    for (id, ty) in [("root", "page"), ("b0", "paragraph")] {
        let block = blocks.insert(&mut txn, id, MapPrelim::default());
        block.insert(&mut txn, "id", id);
        block.insert(&mut txn, "ty", ty);
        block.insert(&mut txn, "data", "{}");
        block.insert(&mut txn, "children", format!("c_{id}"));
        block.insert(&mut txn, "parent", if id == "root" { "" } else { "root" });
        if id != "root" {
            block.insert(&mut txn, "external_id", "t_b0");
            block.insert(&mut txn, "external_type", "text");
        }
    }
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let root_children = children.insert(&mut txn, "c_root", ArrayPrelim::default());
    root_children.push_back(&mut txn, "b0");
    let own = children.insert(&mut txn, "c_b0", ArrayPrelim::default());
    own.push_back(&mut txn, "b0");
    let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
    text_map.insert(&mut txn, "t_b0", TextPrelim::new("hello"));
    drop(txn);
    full_state(&doc)
}

fn deep_any_update(depth: usize) -> Vec<u8> {
    let mut bytes: Vec<u8> = vec![1, 1, 1, 0, 0x28, 1, 4, b'd', b'a', b't', b'a', 1, b'k', 1];
    for _ in 0..depth {
        bytes.push(117);
        bytes.push(1);
    }
    bytes.push(126);
    bytes.push(0);
    bytes
}

fn chain_document(levels: usize) -> Document {
    let mut blocks = HashMap::new();
    let mut children_map = HashMap::new();
    blocks.insert(
        "page".to_string(),
        BlockEntry {
            ty: "page".into(),
            data: json!({}),
            children: "c_page".into(),
            external_id: None,
        },
    );
    children_map.insert("c_page".to_string(), vec!["b0".to_string()]);
    for level in 0..levels {
        blocks.insert(
            format!("b{level}"),
            BlockEntry {
                ty: "paragraph".into(),
                data: json!({"delta": [{"insert": format!("level {level} end")}]}),
                children: format!("c{level}"),
                external_id: None,
            },
        );
        if level + 1 < levels {
            children_map.insert(format!("c{level}"), vec![format!("b{}", level + 1)]);
        }
    }
    Document {
        page_id: "page".into(),
        blocks,
        children_map,
        text_map: HashMap::new(),
    }
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

async fn client_for(server: &MockServer) -> AppFlowyClient {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;
    client
}

fn parse_time(text: &str) -> Duration {
    let start = Instant::now();
    let parsed = parse_rich_text(text);
    let elapsed = start.elapsed();
    assert!(!parsed.is_empty());
    elapsed
}

fn rich(text: &str) -> Value {
    serde_json::to_value(parse_rich_text(text)).unwrap()
}

fn blocks(text: &str) -> Value {
    serde_json::to_value(parse_markdown_to_blocks(text, None)).unwrap()
}

#[test]
fn sanitize_filename_cleans_a_hostile_fallback_like_a_name() {
    let hostile = [
        "../../..",
        "/",
        "\\",
        ".hidden",
        "..",
        ".",
        "",
        " . ",
        "../../etc/passwd",
        "..\\..\\boot.ini",
        "\u{1b}[2J",
        "\u{9b}\u{7f}",
        ".\u{0}.",
    ];
    for name in ["", "..", "/", "\u{7}"] {
        for fallback in hostile {
            let got = sanitize_filename(name, fallback);
            assert!(!got.is_empty(), "{name:?} {fallback:?}");
            assert!(
                got != "." && got != "..",
                "{name:?} {fallback:?} gave {got:?}"
            );
            assert!(
                !got.contains(['/', '\\']),
                "{name:?} {fallback:?} gave {got:?}"
            );
            assert!(!got.starts_with('.'), "{name:?} {fallback:?} gave {got:?}");
            assert!(
                !got.chars().any(char::is_control),
                "{name:?} {fallback:?} gave {got:?}"
            );
        }
    }
}

#[test]
fn sanitize_filename_gives_untitled_when_name_and_fallback_clean_to_nothing() {
    assert_eq!(sanitize_filename("", ""), "untitled");
    assert_eq!(sanitize_filename("", ".."), "untitled");
    assert_eq!(sanitize_filename("..", "."), "untitled");
    assert_eq!(sanitize_filename(" ", "\u{1b}"), "untitled");
}

#[test]
fn sanitize_filename_keeps_a_good_name_and_a_good_fallback() {
    assert_eq!(sanitize_filename("Notes", "../x"), "Notes");
    assert_eq!(sanitize_filename("Relatório é 😀", "x"), "Relatório é 😀");
    assert_eq!(
        sanitize_filename("", "11111111-2222-4333-8444-555555555555"),
        "11111111-2222-4333-8444-555555555555"
    );
    assert_eq!(sanitize_filename("", ".hidden"), "hidden");
    assert_eq!(
        sanitize_filename("..", "../../etc/passwd"),
        "-..-etc-passwd"
    );
    assert_eq!(sanitize_filename("a/b:c", "x"), "a-b-c");
}

#[test]
fn term_safe_replaces_escape_bell_csi_and_delete() {
    assert_eq!(term_safe("red\u{1b}[31m text"), "red\u{fffd}[31m text");
    assert_eq!(term_safe("ring\u{7}"), "ring\u{fffd}");
    assert_eq!(term_safe("csi\u{9b}2J"), "csi\u{fffd}2J");
    assert_eq!(term_safe("del\u{7f}"), "del\u{fffd}");
    assert_eq!(term_safe("back\u{8}\rover"), "back\u{fffd}\u{fffd}over");
    assert_eq!(term_safe("\u{0}\u{80}\u{9f}"), "\u{fffd}\u{fffd}\u{fffd}");
    assert_eq!(
        term_safe("\u{1b}]0;made-up title\u{7}"),
        "\u{fffd}]0;made-up title\u{fffd}"
    );
}

#[test]
fn term_safe_borrows_plain_text_with_accents_emoji_newline_and_tab() {
    let plain = "Olá, café 😀\tcolumn\nsecond line \u{a0}\u{2028} end";
    let got = term_safe(plain);
    assert!(matches!(got, Cow::Borrowed(_)));
    assert_eq!(got, plain);
}

#[test]
fn term_safe_line_also_turns_newline_and_tab_into_spaces() {
    assert_eq!(
        term_safe_line("one\ntwo\tthree\u{1b}"),
        "one two three\u{fffd}"
    );
    assert_eq!(term_safe_line("café 😀"), "café 😀");
}

#[test]
fn table_cell_with_a_newline_stays_on_one_line() {
    let rows = vec![
        vec![
            "1".to_string(),
            "two\nlines\tand\u{1b}[2J".to_string(),
            "x".to_string(),
        ],
        vec!["22".to_string(), "café 😀".to_string(), "y".to_string()],
    ];
    let lines = table_lines(&["ID", "NAME\u{9b}", "LAST"], &rows);
    assert_eq!(
        lines,
        vec![
            "ID  NAME\u{fffd}              LAST",
            "1   two lines and\u{fffd}[2J  x",
            "22  café 😀             y",
        ]
    );
    for line in &lines {
        assert!(!line.chars().any(char::is_control), "{line:?}");
    }
}

#[test]
fn document_with_a_block_cycle_renders_each_block_once_and_ends() {
    let document = decode_document(&cyclic_collab()).expect("decode");
    assert_eq!(document.children_map["c_b0"], vec!["b0"]);
    assert_eq!(document_to_markdown(&document, None), "hello\n");
    assert_eq!(
        document_to_markdown(&document, Some("Title")),
        "# Title\n\nhello\n"
    );
}

#[test]
fn document_whose_block_lists_the_page_as_a_child_renders_and_ends() {
    let mut document = chain_document(3);
    document
        .children_map
        .insert("c2".into(), vec!["page".into(), "b0".into(), "b2".into()]);
    let markdown = document_to_markdown(&document, None);
    assert_eq!(markdown, "level 0 end\n\nlevel 1 end\n\nlevel 2 end\n");
}

#[test]
fn document_nested_deeper_than_256_levels_renders_a_marker_and_stops() {
    let markdown = document_to_markdown(&chain_document(100_000), None);
    assert_eq!(markdown.matches("<!-- nesting too deep -->").count(), 1);
    assert!(markdown.contains("level 256 end"));
    assert!(!markdown.contains("level 257 end"));
    assert!(markdown.ends_with("<!-- nesting too deep -->\n"));
}

#[test]
fn document_nested_256_levels_renders_whole() {
    let markdown = document_to_markdown(&chain_document(257), None);
    assert!(!markdown.contains("nesting too deep"));
    assert!(markdown.ends_with("level 256 end\n"));
}

#[test]
fn deeply_nested_update_is_refused_without_killing_the_process() {
    for depth in [129, 5_000, 100_000, 1_000_000, 20_000_000] {
        let err = decode_document(&deep_any_update(depth)).expect_err("refused");
        assert!(
            err.to_string().contains(NESTING_ERROR),
            "depth {depth}: {err}"
        );
        assert!(
            err.to_string()
                .contains("Open and edit it in the AppFlowy app."),
            "{err}"
        );
    }
}

#[test]
fn value_nested_128_levels_is_still_decoded() {
    for depth in [1, 64, 128] {
        let err = decode_document(&deep_any_update(depth)).expect_err("no document map");
        let text = err.to_string();
        assert!(!text.contains(NESTING_ERROR), "depth {depth}: {text}");
        assert!(
            text.contains("missing the data/document map"),
            "depth {depth}: {text}"
        );
    }
}

#[test]
fn doc_state_over_64_mebibytes_is_refused_before_decoding() {
    assert_eq!(MAX_DOC_STATE_BYTES, 64 * 1024 * 1024);
    let err = decode_document(&vec![0u8; MAX_DOC_STATE_BYTES + 1]).expect_err("refused");
    let text = err.to_string();
    assert!(
        text.contains("is 64.1 MB, more than the 64 MB appf reads"),
        "{text}"
    );
    assert!(text.contains("split into smaller pages"), "{text}");
    assert!(text.contains(IN_THE_APP), "{text}");
}

#[test]
fn bytes_that_are_no_update_give_an_error_and_no_panic() {
    for bytes in [
        vec![],
        vec![0xff; 64],
        vec![1, 1, 1, 0, 0x28],
        deep_any_update(4)[..18].to_vec(),
    ] {
        assert!(decode_document(&bytes).is_err(), "{bytes:?}");
    }
}

#[tokio::test]
async fn deeply_nested_collab_from_the_server_is_refused_without_killing_the_process() {
    let server = MockServer::start_async().await;
    let object = "11111111-2222-4333-8444-555555555555";
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{object}"));
            then.status(200)
                .json_body(ok(json!({"doc_state": deep_any_update(100_000)})));
        })
        .await;
    let client = client_for(&server).await;
    let err = fetch_collab_doc(&client, WS, object, 0)
        .await
        .expect_err("refused");
    let text = err.to_string();
    assert!(text.contains(NESTING_ERROR), "{text}");
    assert!(text.contains(object), "{text}");
}

#[tokio::test]
async fn collab_object_id_that_would_leave_its_path_segment_is_encoded() {
    let server = MockServer::start_async().await;
    let inside = server
        .mock_async(|when, then| {
            when.method(GET).path(format!(
                "/api/workspace/v1/{WS}/collab/..%2F..%2Fadmin%3Fx%3D1%23y"
            ));
            then.status(200)
                .json_body(ok(json!({"doc_state": cyclic_collab()})));
        })
        .await;
    let outside = server
        .mock_async(|when, then| {
            when.path_includes("/admin");
            then.status(200)
                .json_body(ok(json!({"doc_state": cyclic_collab()})));
        })
        .await;
    let client = client_for(&server).await;
    fetch_collab_doc(&client, WS, "../../admin?x=1#y", 0)
        .await
        .expect("fetched");
    inside.assert_async().await;
    outside.assert_calls_async(0).await;
    assert!(fetch_collab_doc(&client, WS, "..", 0).await.is_err());
}

#[test]
fn line_of_200_000_open_brackets_parses_in_under_two_seconds() {
    let limit = Duration::from_secs(2);
    let line = "[".repeat(200_000);
    let elapsed = parse_time(&line);
    assert!(elapsed < limit, "took {elapsed:?}");
    assert_eq!(rich(&line), json!([{"insert": line}]));
    let closed = format!("{line}]");
    let elapsed = parse_time(&closed);
    assert!(elapsed < limit, "took {elapsed:?}");
}

#[test]
fn long_lines_of_other_unclosed_markers_parse_in_under_two_seconds() {
    let limit = Duration::from_secs(2);
    for piece in [
        "*a", "**a ", "~~a ", "`a ", "![a](", "[a](", "[\\", "**a*b ",
    ] {
        let elapsed = parse_time(&piece.repeat(50_000));
        assert!(elapsed < limit, "{piece:?} took {elapsed:?}");
    }
}

#[test]
fn normal_inline_samples_parse_exactly_as_before() {
    assert_eq!(
        rich("plain text with accents é and emoji 😀"),
        json!([{"insert": "plain text with accents é and emoji 😀"}])
    );
    assert_eq!(
        rich("a [link](https://example.com/a) b"),
        json!([
            {"insert": "a "},
            {"insert": "link", "attributes": {"href": "https://example.com/a"}},
            {"insert": " b"}
        ])
    );
    assert_eq!(
        rich("**bold *nested italic* and ~~struck~~** tail"),
        json!([
            {"insert": "bold ", "attributes": {"bold": true}},
            {"insert": "nested italic", "attributes": {"bold": true, "italic": true}},
            {"insert": " and ", "attributes": {"bold": true}},
            {"insert": "struck", "attributes": {"bold": true, "strikethrough": true}},
            {"insert": " tail"}
        ])
    );
    assert_eq!(
        rich("`code [not a link](x)` then *it*"),
        json!([
            {"insert": "code [not a link](x)", "attributes": {"code": true}},
            {"insert": " then "},
            {"insert": "it", "attributes": {"italic": true}}
        ])
    );
    assert_eq!(
        rich("[**bold link**](https://example.com/b)"),
        json!([{"insert": "bold link", "attributes": {"bold": true, "href": "https://example.com/b"}}])
    );
    assert_eq!(
        rich("escaped \\[not a link\\](x) and \\*stars\\*"),
        json!([{"insert": "escaped [not a link](x) and *stars*"}])
    );
    assert_eq!(
        rich("[a\\](b) c"),
        json!([{"insert": "a", "attributes": {"href": "(b"}}, {"insert": " c"}])
    );
    assert_eq!(
        rich("*a **b** c*"),
        json!([
            {"insert": "a ", "attributes": {"italic": true}},
            {"insert": "b", "attributes": {"bold": true, "italic": true}},
            {"insert": " c", "attributes": {"italic": true}}
        ])
    );
    assert_eq!(
        rich("[one](u1)[two](u2) [open"),
        json!([
            {"insert": "one", "attributes": {"href": "u1"}},
            {"insert": "two", "attributes": {"href": "u2"}},
            {"insert": " [open"}
        ])
    );
    assert_eq!(
        rich("![alt text](https://example.com/i.png) after"),
        json!([{"insert": "![alt text](https://example.com/i.png)"}, {"insert": " after"}])
    );
    assert_eq!(
        rich("~~a ~~ b~~ ``x`` [](u) [t]()"),
        json!([
            {"insert": "a ", "attributes": {"strikethrough": true}},
            {"insert": " b~~ `"},
            {"insert": "x", "attributes": {"code": true}},
            {"insert": "` [](u) [t]()"}
        ])
    );
}

#[test]
fn normal_block_samples_with_images_and_math_parse_exactly_as_before() {
    assert_eq!(
        blocks("# Title\n\nText with ![pic](https://example.com/p.png) inside.\n\n- item *one*\n- item [two](https://example.com/2)\n"),
        json!([
            {"type": "heading", "data": {"delta": [{"insert": "Title"}], "level": 1}},
            {"type": "paragraph", "data": {"delta": [{"insert": "Text with "}]}},
            {"type": "image", "data": {"caption": "pic", "url": "https://example.com/p.png"}},
            {"type": "paragraph", "data": {"delta": [{"insert": " inside."}]}},
            {"type": "bulleted_list", "data": {"delta": [
                {"insert": "item "},
                {"attributes": {"italic": true}, "insert": "one"}
            ]}},
            {"type": "bulleted_list", "data": {"delta": [
                {"insert": "item "},
                {"attributes": {"href": "https://example.com/2"}, "insert": "two"}
            ]}}
        ])
    );
    assert_eq!(
        blocks("$$\nE = mc^2\n$$\n\nPrice is $5 and `x_y` stays.\n"),
        json!([
            {"type": "math_equation", "data": {"formula": "E = mc^2"}},
            {"type": "paragraph", "data": {"delta": [
                {"insert": "Price is $5 and "},
                {"attributes": {"code": true}, "insert": "x_y"},
                {"insert": " stays."}
            ]}}
        ])
    );
}

#[test]
fn shared_types_nested_50_000_deep_where_text_and_ids_belong_decode_without_a_crash() {
    let doc = Doc::new();
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = data.insert(&mut txn, "document", MapPrelim::default());
    document.insert(&mut txn, "page_id", "root");
    let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
    let page = blocks.insert(&mut txn, "root", MapPrelim::default());
    page.insert(&mut txn, "ty", "page");
    page.insert(&mut txn, "children", "c_root");
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let root_children = children.insert(&mut txn, "c_root", ArrayPrelim::default());
    let mut array = root_children.push_back(&mut txn, ArrayPrelim::default());
    let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
    let mut map = text_map.insert(&mut txn, "t_root", MapPrelim::default());
    for _ in 0..50_000 {
        array = array.push_back(&mut txn, ArrayPrelim::default());
        map = map.insert(&mut txn, "k", MapPrelim::default());
    }
    drop(txn);
    let document = decode_document(&full_state(&doc)).expect("decode");
    assert_eq!(document.children_map["c_root"], vec![""]);
    assert!(document.text_map["t_root"].is_empty());
    assert_eq!(document_to_markdown(&document, None), "\n");
}
