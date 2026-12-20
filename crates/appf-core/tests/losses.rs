use std::collections::HashMap;
use std::time::{Duration, Instant};

use appf_core::collab::{BlockEntry, Document};
use appf_core::delta::DeltaOp;
use appf_core::losses::Losses;
use appf_core::markdown::{parse_markdown_to_blocks, Block};
use appf_core::render::{document_to_markdown_with_names, render_with_losses};
use serde_json::{json, Map, Value};

struct Node {
    ty: String,
    data: Value,
    delta: Value,
    children: Vec<Node>,
}

fn rich(ty: &str, data: Value, delta: Value, children: Vec<Node>) -> Node {
    Node {
        ty: ty.to_string(),
        data,
        delta,
        children,
    }
}

fn block(ty: &str, data: Value, children: Vec<Node>) -> Node {
    rich(ty, data, Value::Null, children)
}

fn text(ty: &str, plain: &str) -> Node {
    rich(ty, json!({}), json!([{ "insert": plain }]), vec![])
}

fn paragraph(delta: Value) -> Node {
    rich("paragraph", json!({}), delta, vec![])
}

fn holding(ty: &str, children: Vec<Node>) -> Node {
    rich(ty, json!({}), json!([{ "insert": "outer" }]), children)
}

fn imported(parsed: Block) -> Node {
    block(
        &parsed.ty,
        parsed.data,
        parsed.children.into_iter().map(imported).collect(),
    )
}

fn add(document: &mut Document, node: Node) -> String {
    let id = format!("b{}", document.blocks.len());
    let children_key = format!("c-{id}");
    let external_id = match node.delta {
        Value::Null => None,
        delta => {
            let ops: Vec<DeltaOp> = serde_json::from_value(delta).expect("test delta");
            document.text_map.insert(format!("t-{id}"), ops);
            Some(format!("t-{id}"))
        }
    };
    document.blocks.insert(
        id.clone(),
        BlockEntry {
            ty: node.ty,
            data: node.data,
            children: children_key.clone(),
            external_id,
        },
    );
    let child_ids: Vec<String> = node
        .children
        .into_iter()
        .map(|child| add(document, child))
        .collect();
    document.children_map.insert(children_key, child_ids);
    id
}

fn document(nodes: Vec<Node>) -> Document {
    let mut document = Document {
        page_id: String::new(),
        blocks: HashMap::new(),
        children_map: HashMap::new(),
        text_map: HashMap::new(),
    };
    document.page_id = add(&mut document, block("page", json!({}), nodes));
    document
}

fn from_markdown(markdown: &str) -> Document {
    let parsed = parse_markdown_to_blocks(markdown, None);
    document(parsed.into_iter().map(imported).collect())
}

fn losses_in(document: &Document) -> Losses {
    render_with_losses(document, None, &HashMap::new()).losses
}

fn losses_of(nodes: Vec<Node>) -> Losses {
    losses_in(&document(nodes))
}

fn assert_losses(nodes: Vec<Node>, expected: &str) {
    assert_eq!(losses_of(nodes).to_string(), expected);
}

fn cell(nodes: Vec<Node>) -> Node {
    block("simple_table_cell", json!({}), nodes)
}

fn row(cells: Vec<Node>) -> Node {
    block("simple_table_row", json!({}), cells)
}

fn table_with(data: Value, nodes: Vec<Node>) -> Node {
    let mut settings = json!({ "enable_header_row": true });
    if let (Some(settings), Value::Object(data)) = (settings.as_object_mut(), data) {
        settings.extend(data);
    }
    let rows = vec![
        row(vec![cell(vec![text("paragraph", "Name")])]),
        row(vec![cell(nodes)]),
    ];
    block("simple_table", settings, rows)
}

fn table(data: Value) -> Node {
    table_with(data, vec![text("paragraph", "value")])
}

fn mention(mention: Value) -> Value {
    json!([{ "insert": "$", "attributes": { "mention": mention } }])
}

fn marked(attributes: Value) -> Node {
    paragraph(json!([{ "insert": "a " }, { "insert": "word", "attributes": attributes }]))
}

const IMAGE: &str = "https://x.example/p.png";

fn image(extra: Value) -> Node {
    let mut data = json!({ "url": IMAGE, "caption": "a picture" });
    if let (Some(data), Value::Object(extra)) = (data.as_object_mut(), extra) {
        data.extend(extra);
    }
    block("image", data, vec![])
}

fn lossy_samples() -> Vec<(&'static str, Vec<Node>)> {
    let address = json!({ "url": "https://x.example/f", "name": "f" });
    vec![
        ("1 toggle", vec![text("toggle_list", "more")]),
        (
            "1 toggle",
            vec![rich(
                "toggle_list",
                json!({ "level": 2 }),
                json!([{ "insert": "more" }]),
                vec![],
            )],
        ),
        (
            "1 toggle",
            vec![holding("toggle_list", vec![text("paragraph", "hidden")])],
        ),
        ("1 callout", vec![text("callout", "note")]),
        (
            "1 column layout",
            vec![block(
                "simple_columns",
                json!({}),
                vec![
                    block("simple_column", json!({}), vec![text("paragraph", "left")]),
                    block("simple_column", json!({}), vec![text("paragraph", "right")]),
                ],
            )],
        ),
        ("1 video", vec![block("video", address.clone(), vec![])]),
        (
            "1 audio clip",
            vec![block("audio", address.clone(), vec![])],
        ),
        (
            "1 file attachment",
            vec![block("file", address.clone(), vec![])],
        ),
        ("1 PDF", vec![block("pdf", address.clone(), vec![])]),
        (
            "1 Google Drive file",
            vec![block("google_drive", address.clone(), vec![])],
        ),
        (
            "1 link preview",
            vec![block("link_preview", address.clone(), vec![])],
        ),
        (
            "1 photo gallery",
            vec![block(
                "multi_image",
                json!({ "images": [{ "url": IMAGE }] }),
                vec![],
            )],
        ),
        (
            "1 table of contents",
            vec![block("outline", json!({}), vec![])],
        ),
        (
            "1 sub-page link",
            vec![block("sub_page", json!({ "view_id": "v1" }), vec![])],
        ),
        (
            "1 page link",
            vec![block("linked_page", json!({ "view_id": "v1" }), vec![])],
        ),
        (
            "1 embedded database",
            vec![block("grid", json!({ "view_id": "v1" }), vec![])],
        ),
        (
            "1 embedded database",
            vec![block("board", json!({}), vec![])],
        ),
        (
            "1 unsupported block",
            vec![block("hologram", json!({}), vec![])],
        ),
        ("1 unsupported block", vec![text("hologram", "words")]),
        (
            "1 unsupported block",
            vec![block("hologram", address, vec![])],
        ),
        (
            "1 image without an address",
            vec![block("image", json!({}), vec![])],
        ),
        (
            "1 image with a bracket in its caption",
            vec![image(json!({ "caption": "see [1]" }))],
        ),
        ("1 image size", vec![image(json!({ "width": 320.5 }))]),
        (
            "1 image alignment",
            vec![image(json!({ "align": "right" }))],
        ),
        (
            "1 image link",
            vec![image(json!({ "link": "https://x.example" }))],
        ),
        (
            "1 empty table",
            vec![block("simple_table", json!({}), vec![])],
        ),
        ("1 empty table", vec![block("table", json!({}), vec![])]),
        (
            "1 table without a header row",
            vec![table(json!({ "enable_header_row": false }))],
        ),
        (
            "1 table with a header column",
            vec![table(json!({ "enable_header_column": true }))],
        ),
        (
            "1 table with its own column widths",
            vec![table(json!({ "column_widths": { "0": 300 } }))],
        ),
        (
            "1 table with bold rows or columns",
            vec![table(json!({ "row_bold_attributes": { "0": true } }))],
        ),
        (
            "1 text alignment",
            vec![table(json!({ "column_aligns": { "0": "right" } }))],
        ),
        (
            "1 colour",
            vec![table(json!({ "row_colors": { "0": "#ff0000" } }))],
        ),
        (
            "1 block inside a table cell",
            vec![table_with(json!({}), vec![text("quote", "item")])],
        ),
        (
            "1 block inside a quote or callout",
            vec![holding("quote", vec![text("bulleted_list", "item")])],
        ),
        (
            "1 indented block",
            vec![holding("paragraph", vec![text("paragraph", "inner")])],
        ),
        (
            "1 caption",
            vec![rich(
                "code",
                json!({ "caption": "c" }),
                json!([{ "insert": "x = 1" }]),
                vec![],
            )],
        ),
        (
            "1 text alignment",
            vec![rich(
                "paragraph",
                json!({ "align": "center" }),
                json!([{ "insert": "x" }]),
                vec![],
            )],
        ),
        (
            "1 colour",
            vec![rich(
                "heading",
                json!({ "level": 1, "bgColor": "0xffff0000" }),
                json!([{ "insert": "x" }]),
                vec![],
            )],
        ),
        (
            "1 page mention",
            vec![paragraph(mention(json!({ "type": "childPage" })))],
        ),
        (
            "1 page mention",
            vec![paragraph(mention(
                json!({ "type": "page", "page_id": "v1", "database_id": "d1", "row_id": "r1" }),
            ))],
        ),
        (
            "1 reminder",
            vec![paragraph(mention(json!({
                "type": "date", "date": "2026-01-02T00:00:00Z", "reminder_id": "r1",
                "reminder_option": "everyMinute",
            })))],
        ),
        (
            "1 mention",
            vec![paragraph(mention(json!({ "type": "planet" })))],
        ),
        (
            "1 colour",
            vec![marked(json!({ "font_color": "0xffff0000" }))],
        ),
        (
            "1 colour",
            vec![marked(json!({ "bg_color": "0xff00ff00" }))],
        ),
        ("1 font", vec![marked(json!({ "font_family": "Roboto" }))]),
        ("1 text size", vec![marked(json!({ "font_size": 24 }))]),
        (
            "1 other text style",
            vec![marked(json!({ "superscript": true }))],
        ),
        (
            "1 text direction",
            vec![rich(
                "paragraph",
                json!({ "textDirection": "rtl" }),
                json!([{ "insert": "x" }]),
                vec![],
            )],
        ),
        (
            "1 comment on text",
            vec![marked(json!({ "comment-ids": ["c1"] }))],
        ),
        (
            "1 block reference",
            vec![marked(json!({ "reference": { "id": "b1" } }))],
        ),
        (
            "1 text style",
            vec![paragraph(
                json!([{ "insert": "a`b", "attributes": { "code": true } }]),
            )],
        ),
        (
            "1 text style",
            vec![rich(
                "code",
                json!({}),
                json!([{ "insert": "x", "attributes": { "bold": true } }]),
                vec![],
            )],
        ),
    ]
}

const PLAIN: &str = "\
# Title

A paragraph with **bold**, *italic*, ***both***, ~~struck~~, `code`, <u>underline</u> and a
[link](https://x.example/A_%28b%29%20c), typed \\*stars\\*<br>and a second line.

- bullet
  - nested

    a paragraph in the list
- [x] done
  - [ ] open

1. first
2. second

> a quote with **bold**

```rust
let x = a * b[0];
```

| Name | Value |
| --- | --- |
| **a** | b\\|c |
| | `2` |

![a picture](https://x.example/p.png)

$$
E = mc^2
$$

***
";

fn comparable_data(ty: &str, data: &Value) -> Map<String, Value> {
    let is_default = |key: &str, value: &Value| match key {
        "delta" => true,
        "language" => value == "text",
        "enable_header_column" => value == false,
        "column_widths" => value
            .as_object()
            .is_some_and(|widths| widths.values().all(|width| width == 150)),
        "align" if ty == "image" => value == "center",
        _ => value == "",
    };
    data.as_object()
        .into_iter()
        .flatten()
        .filter(|(key, value)| !is_default(key, value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn comparable_text(document: &Document, block: &BlockEntry) -> Vec<Value> {
    let from_map = block
        .external_id
        .as_ref()
        .and_then(|id| document.text_map.get(id))
        .cloned();
    let ops: Vec<DeltaOp> = from_map.unwrap_or_else(|| {
        let delta = block.data.get("delta").cloned().unwrap_or(json!([]));
        serde_json::from_value(delta).expect("test delta")
    });
    ops.iter()
        .flat_map(|op| {
            let marks = op.attributes.clone().unwrap_or_default();
            op.insert
                .chars()
                .map(move |ch| json!([ch, marks]))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn comparable(document: &Document, id: &str) -> Value {
    let block = &document.blocks[id];
    let children: Vec<Value> = document
        .children_map
        .get(&block.children)
        .into_iter()
        .flatten()
        .map(|child| comparable(document, child))
        .collect();
    json!({
        "type": block.ty,
        "data": comparable_data(&block.ty, &block.data),
        "text": comparable_text(document, block),
        "children": children,
    })
}

fn comes_back(document: &Document) -> bool {
    let markdown = render_with_losses(document, None, &HashMap::new()).markdown;
    let back = from_markdown(&markdown);
    comparable(document, &document.page_id) == comparable(&back, &back.page_id)
}

#[test]
fn each_kind_of_loss_is_counted_once_under_its_own_name() {
    for (expected, nodes) in lossy_samples() {
        assert_losses(nodes, expected);
    }
}

#[test]
fn every_counted_sample_really_changes_on_the_way_back() {
    for (kind, nodes) in lossy_samples() {
        assert!(!comes_back(&document(nodes)), "{kind} came back whole");
    }
}

#[test]
fn a_plain_document_loses_nothing_and_comes_back_the_same() {
    let plain = from_markdown(PLAIN);
    assert_eq!(losses_in(&plain), Losses::default());
    assert!(comes_back(&plain));
}

#[test]
fn blocks_that_survive_are_not_counted() {
    for nodes in [
        vec![table(
            json!({ "enable_header_column": false, "column_widths": { "0": 150 } }),
        )],
        vec![image(json!({ "align": "center" }))],
        vec![
            text("bulleted_list", "a"),
            text("numbered_list", "b"),
            text("numbered_list", "c"),
        ],
        vec![holding(
            "bulleted_list",
            vec![
                text("paragraph", "inner"),
                image(json!({})),
                text("quote", "said"),
                holding("todo_list", vec![table(json!({}))]),
            ],
        )],
        vec![
            text("paragraph", "# not a heading"),
            text("paragraph", "- *not* a [list](x)"),
        ],
        vec![text("code", "```\na\n\n  b")],
        vec![marked(
            json!({ "bold": true, "italic": true, "href": "https://x.example/(a) b" }),
        )],
        vec![marked(
            json!({ "bold": false, "font_color": null, "mention": null }),
        )],
    ] {
        let document = document(nodes);
        assert_eq!(losses_in(&document).to_string(), "");
    }
}

#[test]
fn defaults_and_empty_blocks_are_not_counted() {
    assert_losses(vec![], "");
    assert_losses(vec![block("paragraph", json!({}), vec![])], "");
    assert_losses(
        vec![rich(
            "paragraph",
            json!({ "align": "left" }),
            json!([{ "insert": "x" }]),
            vec![],
        )],
        "",
    );
    assert_losses(vec![table(json!({ "column_widths": { "0": 160.0 } }))], "");
    assert_losses(
        vec![table_with(
            json!({}),
            vec![text("paragraph", "a"), text("paragraph", "b")],
        )],
        "",
    );
}

#[test]
fn a_colour_that_shows_nothing_is_not_counted() {
    for colour in ["", "transparent", "0x00000000", "0x00ffffff"] {
        let data = json!({ "bgColor": colour });
        assert_losses(
            vec![rich("paragraph", data, json!([{ "insert": "x" }]), vec![])],
            "",
        );
        assert_losses(vec![marked(json!({ "bg_color": colour }))], "");
    }
}

#[test]
fn a_coloured_callout_is_one_callout_and_one_colour() {
    let data = json!({ "bgColor": "0xffffeeaa", "textColor": "0xff000000", "icon": "!" });
    assert_losses(
        vec![rich("callout", data, json!([{ "insert": "note" }]), vec![])],
        "1 callout, 1 colour",
    );
}

#[test]
fn a_table_with_many_coloured_cells_is_one_colour() {
    let mut coloured = table(json!({ "row_colors": { "0": "#ff0000", "1": "#00ff00" } }));
    for row in &mut coloured.children {
        row.children[0].data = json!({ "bgColor": "#0000ff" });
    }
    assert_losses(vec![coloured], "1 colour");
}

#[test]
fn an_old_style_table_has_no_header_row() {
    let old_cell = |row: u64, content: &str| {
        block(
            "table/cell",
            json!({ "rowPosition": row, "colPosition": 0, "rowBackgroundColor": "#ff0000" }),
            vec![text("paragraph", content)],
        )
    };
    assert_losses(
        vec![block(
            "table",
            json!({}),
            vec![old_cell(0, "a"), old_cell(1, "b")],
        )],
        "1 colour, 1 table without a header row",
    );
}

#[test]
fn one_mention_or_colour_split_over_pieces_counts_once() {
    let page = json!({ "type": "page", "page_id": "v1", "row_id": "r1" });
    let other = json!({ "type": "page", "page_id": "v1", "row_id": "r2" });
    assert_losses(
        vec![paragraph(json!([
            { "insert": "$", "attributes": { "mention": page } },
            { "insert": "$", "attributes": { "mention": page, "bold": true } },
        ]))],
        "1 page mention",
    );
    assert_losses(
        vec![paragraph(json!([
            { "insert": "$", "attributes": { "mention": page } },
            { "insert": "$", "attributes": { "mention": other } },
            { "insert": " then " },
            { "insert": "$", "attributes": { "mention": page } },
        ]))],
        "3 page mentions",
    );
    assert_losses(
        vec![paragraph(json!([
            { "insert": "one ", "attributes": { "font_color": "0xffff0000" } },
            { "insert": "colour", "attributes": { "font_color": "0xffff0000", "bold": true } },
        ]))],
        "1 colour",
    );
}

#[test]
fn mentions_and_formulas_that_come_back_from_markdown_are_not_counted() {
    let web = |mention: Value| json!([{ "insert": "@", "attributes": { "mention": mention } }]);
    let nodes = vec![
        paragraph(web(json!({ "type": "page", "page_id": "v1" }))),
        paragraph(web(json!({ "type": "childPage", "page_id": "v1" }))),
        paragraph(web(
            json!({ "type": "page", "page_id": "v1", "block_id": "b1" }),
        )),
        paragraph(web(
            json!({ "type": "date", "date": "2026-01-02T00:00:00.000", "include_time": false }),
        )),
        paragraph(web(json!({
            "type": "date", "date": "2026-01-02T09:00:00.000", "include_time": true,
            "reminder_id": "r1", "reminder_option": "oneHourBefore",
        }))),
        paragraph(web(
            json!({ "type": "person", "person_id": "p1", "person_name": "Sample" }),
        )),
        paragraph(web(
            json!({ "type": "externalLink", "url": "https://x.example" }),
        )),
        marked(json!({ "formula": "x^2" })),
    ];
    assert_losses(nodes, "");
}

#[test]
fn one_comment_on_several_pieces_of_text_counts_once() {
    let commented = || marked(json!({ "comment-ids": ["c1"] }));
    assert_losses(vec![commented(), commented()], "1 comment on text");
}

#[test]
fn losses_inside_lost_blocks_and_table_cells_are_counted_too() {
    let row_link = || {
        paragraph(mention(
            json!({ "type": "page", "page_id": "v1", "row_id": "r1" }),
        ))
    };
    assert_losses(
        vec![
            holding("toggle_list", vec![row_link()]),
            table_with(json!({}), vec![row_link()]),
        ],
        "2 page mentions, 1 toggle",
    );
}

#[test]
fn the_text_of_a_database_block_is_not_shown_and_not_counted() {
    let delta = json!([{ "insert": "x", "attributes": { "font_color": "0xffff0000" } }]);
    assert_losses(
        vec![rich("grid", json!({ "view_id": "v1" }), delta, vec![])],
        "1 embedded database",
    );
}

#[test]
fn the_start_number_of_a_list_is_not_lost() {
    let item = |number: u64| {
        rich(
            "numbered_list",
            json!({ "number": number }),
            json!([{ "insert": "x" }]),
            vec![],
        )
    };
    assert_losses(vec![item(3), item(4), item(5)], "");
    assert_losses(vec![item(1), item(2)], "");
    assert!(comes_back(&document(vec![item(3), item(4), item(5)])));
}

#[test]
fn blocks_the_page_does_not_reach_are_not_counted() {
    let mut document = document(vec![text("paragraph", "shown")]);
    add(&mut document, text("callout", "orphan"));
    assert_eq!(losses_in(&document).to_string(), "");
}

#[test]
fn a_block_reached_twice_is_counted_once() {
    let mut document = document(vec![text("callout", "note")]);
    let page_children = document.blocks[&document.page_id].children.clone();
    let callout = document.children_map[&page_children][0].clone();
    let callout_children = document.blocks[&callout].children.clone();
    let cycle = vec![callout.clone(), document.page_id.clone()];
    document.children_map.insert(callout_children, cycle);
    document
        .children_map
        .insert(page_children, vec![callout.clone(), callout]);
    assert_eq!(losses_in(&document).to_string(), "1 callout");
}

#[test]
fn a_part_nested_past_the_limit_is_counted_once() {
    let nested = |levels: usize| {
        (0..levels).fold(text("bulleted_list", "deepest"), |inner, _| {
            holding("bulleted_list", vec![inner])
        })
    };
    assert_losses(vec![nested(256)], "");
    assert_losses(vec![nested(300)], "1 part nested too deep");
}

#[test]
fn several_kinds_read_as_one_english_sentence_part() {
    let headless = || table(json!({ "enable_header_row": false }));
    let gallery = || {
        block(
            "multi_image",
            json!({ "images": [{ "url": IMAGE }] }),
            vec![],
        )
    };
    let losses = losses_of(vec![
        headless(),
        headless(),
        gallery(),
        gallery(),
        text("toggle_list", "x"),
    ]);
    assert_eq!(
        losses.to_string(),
        "2 photo galleries, 2 tables without a header row, 1 toggle"
    );
    assert_eq!(
        serde_json::to_value(&losses).expect("json"),
        json!({ "photo gallery": 2, "table without a header row": 2, "toggle": 1 })
    );
}

#[test]
fn counting_leaves_the_markdown_as_it_was() {
    let nodes = lossy_samples()
        .into_iter()
        .flat_map(|(_, nodes)| nodes)
        .collect();
    let document = document(nodes);
    let names = HashMap::new();
    assert_eq!(
        render_with_losses(&document, Some("Title"), &names).markdown,
        document_to_markdown_with_names(&document, Some("Title"), &names)
    );
}

#[test]
fn counting_takes_linear_time_on_a_large_hostile_document() {
    let limit = Duration::from_secs(5);
    let pieces: Vec<Value> = (0..50_000)
        .map(|at| {
            json!({ "insert": "a`*", "attributes": {
                "code": at % 2 == 0,
                "href": format!("https://x.example/{at}"),
                "font_color": format!("0xff{at:06}"),
                "comment-ids": [format!("c{at}")],
            } })
        })
        .collect();
    let one_long_text = document(vec![paragraph(Value::Array(pieces))]);
    let many_blocks = document((0..50_000).map(|_| text("callout", "x")).collect());
    let brackets = document(vec![text("paragraph", &"[<u>**`".repeat(50_000))]);
    for document in [one_long_text, many_blocks, brackets] {
        let started = Instant::now();
        losses_in(&document);
        assert!(started.elapsed() < limit, "took {:?}", started.elapsed());
    }
}

#[test]
fn plain_text_with_tabs_and_carriage_returns_comes_back_with_its_style() {
    let delta = json!([{ "insert": "a\tb\rc " }, { "insert": "\u{a0}d\u{3000}é" }]);
    let shown = render_with_losses(&document(vec![paragraph(delta)]), None, &HashMap::new());
    assert_eq!(shown.markdown, "a\tbc \u{a0}d\u{3000}é\n");
    assert_eq!(shown.losses.to_string(), "");
}

#[test]
fn flat_lists_in_a_table_cell_are_not_counted_and_come_back() {
    let document = from_markdown("| A |\n| --- |\n| before<br>- [x] a<br>- b<br>1. c |\n");
    assert_eq!(losses_in(&document).to_string(), "");
    assert!(comes_back(&document));
}

#[test]
fn a_block_nested_under_a_list_item_in_a_table_cell_is_counted() {
    assert_losses(
        vec![table_with(
            json!({}),
            vec![holding("todo_list", vec![text("paragraph", "under")])],
        )],
        "1 block inside a table cell",
    );
}
