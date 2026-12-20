use std::collections::HashMap;
use std::time::{Duration, Instant};

use appf_core::collab::{BlockEntry, Document};
use appf_core::delta::DeltaOp;
use appf_core::render::{delta_to_markdown, document_to_markdown, document_to_markdown_with_names};
use serde_json::{json, Value};

struct Node {
    ty: &'static str,
    data: Value,
    delta: Value,
    children: Vec<Node>,
}

fn block(ty: &'static str, data: Value, children: Vec<Node>) -> Node {
    Node {
        ty,
        data,
        delta: Value::Null,
        children,
    }
}

fn text(ty: &'static str, plain: &str) -> Node {
    rich(ty, json!({}), json!([{ "insert": plain }]), vec![])
}

fn rich(ty: &'static str, data: Value, delta: Value, children: Vec<Node>) -> Node {
    Node {
        ty,
        data,
        delta,
        children,
    }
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
            ty: node.ty.to_string(),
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

fn render(nodes: Vec<Node>) -> String {
    document_to_markdown(&document(nodes), None)
}

fn inline(delta: Value) -> String {
    let ops: Vec<DeltaOp> = serde_json::from_value(delta).expect("test delta");
    delta_to_markdown(&ops)
}

fn cell(nodes: Vec<Node>) -> Node {
    block("simple_table_cell", json!({}), nodes)
}

fn row(cells: Vec<Node>) -> Node {
    block("simple_table_row", json!({}), cells)
}

fn old_cell(row: u64, col: u64, content: &str) -> Node {
    block(
        "table/cell",
        json!({ "rowPosition": row, "colPosition": col }),
        vec![text("paragraph", content)],
    )
}

#[test]
fn simple_table_in_the_web_shape_becomes_a_markdown_table() {
    let table = block(
        "simple_table",
        json!({ "enable_header_row": true }),
        vec![
            row(vec![
                cell(vec![text("paragraph", "Name")]),
                cell(vec![text("paragraph", "Note")]),
            ]),
            row(vec![
                cell(vec![rich(
                    "paragraph",
                    json!({}),
                    json!([{ "insert": "bold", "attributes": { "bold": true } }]),
                    vec![],
                )]),
                cell(vec![text("paragraph", "a|b"), text("paragraph", "second")]),
            ]),
        ],
    );
    assert_eq!(
        render(vec![table]),
        "| Name | Note |\n| --- | --- |\n| **bold** | a\\|b<br>second |\n"
    );
}

#[test]
fn simple_table_cell_shows_a_list_and_an_image_it_holds() {
    let table = block(
        "simple_table",
        json!({}),
        vec![row(vec![cell(vec![
            text("bulleted_list", "one"),
            text("bulleted_list", "two"),
            block("image", json!({ "url": "https://x.example/i.png" }), vec![]),
        ])])],
    );
    assert_eq!(
        render(vec![table]),
        "| - one<br>- two<br>![](https://x.example/i.png) |\n| --- |\n"
    );
}

#[test]
fn simple_table_without_rows_is_named_and_a_stray_child_is_still_shown() {
    let table = block("simple_table", json!({}), vec![text("paragraph", "stray")]);
    assert_eq!(
        render(vec![table]),
        "<!-- simple_table: empty -->\n\nstray\n"
    );
}

#[test]
fn old_table_places_cells_by_row_and_column_position() {
    let table = block(
        "table",
        json!({ "rowsLen": 2, "colsLen": 2 }),
        vec![
            old_cell(1, 1, "d"),
            old_cell(0, 1, "b"),
            old_cell(1, 0, "c"),
            old_cell(0, 0, "a"),
        ],
    );
    assert_eq!(render(vec![table]), "| a | b |\n| --- | --- |\n| c | d |\n");
}

#[test]
fn old_table_with_huge_positions_stays_small() {
    let far = 9_000_000_000_000_000u64;
    let table = block(
        "table",
        json!({}),
        vec![
            old_cell(0, 0, "a"),
            old_cell(far, far, "z"),
            old_cell(far, 0, "y"),
        ],
    );
    assert_eq!(render(vec![table]), "| a |  |\n| --- | --- |\n| y | z |\n");
}

#[test]
fn old_table_with_cells_on_a_long_diagonal_does_not_build_a_square_grid() {
    let cells: Vec<Node> = (0..4000).map(|at| old_cell(at, at, "x")).collect();
    let started = Instant::now();
    let markdown = render(vec![block("table", json!({}), cells)]);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(markdown.matches('x').count(), 4000);
    assert!(markdown.len() < 200_000, "length {}", markdown.len());
}

#[test]
fn simple_table_with_one_very_wide_row_does_not_pad_every_row() {
    let wide = row((0..3000)
        .map(|_| cell(vec![text("paragraph", "w")]))
        .collect());
    let mut rows = vec![wide];
    rows.extend((0..3000).map(|_| row(vec![cell(vec![text("paragraph", "n")])])));
    let started = Instant::now();
    let markdown = render(vec![block("simple_table", json!({}), rows)]);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(markdown.matches('n').count(), 3000);
    assert!(markdown.len() < 200_000, "length {}", markdown.len());
}

#[test]
fn table_cell_that_points_back_at_its_table_ends() {
    let mut document = document(vec![block(
        "simple_table",
        json!({}),
        vec![row(vec![cell(vec![text("paragraph", "inside")])])],
    )]);
    let table_id = document
        .blocks
        .iter()
        .find(|(_, block)| block.ty == "simple_table")
        .map(|(id, _)| id.clone())
        .expect("table");
    let cell_children = document
        .blocks
        .values()
        .find(|block| block.ty == "simple_table_cell")
        .map(|block| block.children.clone())
        .expect("cell");
    document
        .children_map
        .get_mut(&cell_children)
        .expect("cell children")
        .push(table_id);
    assert_eq!(
        document_to_markdown(&document, None),
        "| inside |\n| --- |\n"
    );
}

#[test]
fn columns_show_their_content_one_after_another() {
    let columns = block(
        "simple_columns",
        json!({}),
        vec![
            block(
                "simple_column",
                json!({ "ratio": 0.5 }),
                vec![text("paragraph", "left")],
            ),
            block(
                "simple_column",
                json!({ "ratio": 0.5 }),
                vec![
                    text("bulleted_list", "right one"),
                    text("bulleted_list", "right two"),
                ],
            ),
        ],
    );
    assert_eq!(render(vec![columns]), "left\n\n- right one\n- right two\n");
}

#[test]
fn columns_that_hold_nothing_are_named() {
    let columns = block(
        "simple_columns",
        json!({}),
        vec![
            block("simple_column", json!({}), vec![text("paragraph", "")]),
            block("simple_column", json!({}), vec![]),
        ],
    );
    assert_eq!(
        render(vec![
            text("paragraph", "before"),
            columns,
            text("paragraph", "after")
        ]),
        "before\n\n<!-- simple_columns: empty -->\n\nafter\n"
    );
}

#[test]
fn toggle_shows_its_title_and_then_its_children() {
    let toggle = rich(
        "toggle_list",
        json!({ "collapsed": true }),
        json!([{ "insert": "Details" }]),
        vec![
            text("paragraph", "hidden text"),
            text("bulleted_list", "hidden item"),
        ],
    );
    assert_eq!(
        render(vec![toggle]),
        "Details\n\nhidden text\n\n- hidden item\n"
    );
}

#[test]
fn toggle_heading_is_a_heading_of_its_level() {
    let toggle = rich(
        "toggle_list",
        json!({ "level": 2 }),
        json!([{ "insert": "Section" }]),
        vec![text("paragraph", "body")],
    );
    assert_eq!(render(vec![toggle]), "## Section\n\nbody\n");
}

#[test]
fn callout_is_a_quote_with_its_emoji_and_its_children_stay_inside_the_quote() {
    let callout = rich(
        "callout",
        json!({ "icon": "💡" }),
        json!([{ "insert": "Remember" }]),
        vec![
            text("paragraph", "the details"),
            text("bulleted_list", "a point"),
        ],
    );
    assert_eq!(
        render(vec![callout, text("paragraph", "after")]),
        "> 💡 Remember\n>\n> the details\n>\n> - a point\n\nafter\n"
    );
}

#[test]
fn callout_with_a_web_icon_object_shows_only_its_text() {
    let callout = rich(
        "callout",
        json!({ "icon": "{\"groupName\":\"a\",\"iconName\":\"b\"}", "icon_type": "icon" }),
        json!([{ "insert": "Note" }]),
        vec![],
    );
    assert_eq!(render(vec![callout]), "> Note\n");
}

#[test]
fn quote_keeps_its_children_inside_the_quote() {
    let quote = rich(
        "quote",
        json!({}),
        json!([{ "insert": "said" }]),
        vec![text("paragraph", "and more")],
    );
    assert_eq!(render(vec![quote]), "> said\n>\n> and more\n");
}

#[test]
fn link_preview_is_a_link_with_its_name_or_its_address() {
    let named = block(
        "link_preview",
        json!({ "url": "https://x.example/a", "link_name": "Example" }),
        vec![],
    );
    let bare = block(
        "link_preview",
        json!({ "url": "https://x.example/b" }),
        vec![],
    );
    let empty = block("link_preview", json!({}), vec![]);
    assert_eq!(
        render(vec![named, bare, empty]),
        "[Example](https://x.example/a)\n\n[https://x.example/b](https://x.example/b)\n\n<!-- link_preview: no address -->\n"
    );
}

#[test]
fn file_video_audio_and_pdf_are_links_with_their_names() {
    let nodes = vec![
        block(
            "file",
            json!({ "name": "Report.pdf", "url": "https://x.example/r.pdf" }),
            vec![],
        ),
        block("video", json!({ "url": "https://x.example/v.mp4" }), vec![]),
        block(
            "audio",
            json!({ "name": "Talk", "url": "https://x.example/t.mp3" }),
            vec![],
        ),
        block(
            "pdf",
            json!({ "name": "Paper", "url": "https://x.example/p (1).pdf" }),
            vec![],
        ),
        block("file", json!({ "name": "Pending" }), vec![]),
    ];
    assert_eq!(
        render(nodes),
        "[Report.pdf](https://x.example/r.pdf)\n\n[video](https://x.example/v.mp4)\n\n[Talk](https://x.example/t.mp3)\n\n[Paper](https://x.example/p%20%281%29.pdf)\n\n<!-- file: Pending, no address -->\n"
    );
}

#[test]
fn image_without_an_address_is_named_and_a_gallery_lists_every_image() {
    let nodes = vec![
        block("image", json!({ "url": "" }), vec![]),
        block(
            "multi_image",
            json!({ "images": [{ "type": 2, "url": "https://x.example/1.png" }, { "type": 2, "url": "https://x.example/2.png" }] }),
            vec![],
        ),
        block("multi_image", json!({ "images": [] }), vec![]),
    ];
    assert_eq!(
        render(nodes),
        "<!-- image: no address -->\n\n![](https://x.example/1.png)\n![](https://x.example/2.png)\n\n<!-- multi_image: no images -->\n"
    );
}

#[test]
fn math_block_is_fenced_with_dollars_even_when_empty() {
    let nodes = vec![
        block("math_equation", json!({ "formula": "E=mc^2" }), vec![]),
        block("math_equation", json!({ "formula": "" }), vec![]),
    ];
    assert_eq!(render(nodes), "$$\nE=mc^2\n$$\n\n$$\n$$\n");
}

#[test]
fn outline_is_a_short_note() {
    assert_eq!(
        render(vec![block("outline", json!({ "depth": 3 }), vec![])]),
        "<!-- outline: table of contents of this page -->\n"
    );
}

#[test]
fn sub_page_and_linked_page_are_link_lines_with_the_page_id() {
    let nodes = vec![
        block(
            "sub_page",
            json!({ "view_id": "11111111-1111-4111-8111-111111111111" }),
            vec![],
        ),
        block(
            "linked_page",
            json!({ "view_id": "22222222-2222-4222-8222-222222222222" }),
            vec![],
        ),
        block("sub_page", json!({}), vec![]),
    ];
    assert_eq!(
        render(nodes),
        "[Sub-page](11111111-1111-4111-8111-111111111111)\n\n[Linked page](22222222-2222-4222-8222-222222222222)\n\n<!-- sub_page: no page id -->\n"
    );
}

#[test]
fn embedded_databases_are_link_lines_with_their_kind_and_view_id() {
    let kinds = [
        ("grid", "Grid"),
        ("board", "Board"),
        ("calendar", "Calendar"),
        ("list", "List"),
        ("chart", "Chart"),
        ("gallery", "Gallery"),
        ("feed", "Feed"),
        ("timeline", "Timeline"),
        ("dashboard", "Dashboard"),
    ];
    for (ty, label) in kinds {
        let node = block(ty, json!({ "view_id": "v-1", "parent_id": "p-1" }), vec![]);
        assert_eq!(render(vec![node]), format!("[{label} database](v-1)\n"));
    }
    let by_list = block("grid", json!({ "view_ids": ["v-2", "v-3"] }), vec![]);
    assert_eq!(render(vec![by_list]), "[Grid database](v-2)\n");
    let nothing = block("board", json!({}), vec![]);
    assert_eq!(render(vec![nothing]), "<!-- board: no view id -->\n");
}

#[test]
fn names_given_by_the_caller_replace_the_generic_labels() {
    let page = "11111111-1111-4111-8111-111111111111";
    let names = HashMap::from([
        (page.to_string(), "Road [map]".to_string()),
        ("v-1".to_string(), "Tasks".to_string()),
    ]);
    let document = document(vec![
        block("sub_page", json!({ "view_id": page }), vec![]),
        block("grid", json!({ "view_id": "v-1" }), vec![]),
        rich(
            "paragraph",
            json!({}),
            json!([
                { "insert": "See " },
                { "insert": "$", "attributes": { "mention": { "type": "page", "page_id": page } } }
            ]),
            vec![],
        ),
    ]);
    assert_eq!(
        document_to_markdown_with_names(&document, None, &names),
        format!("[Road \\[map\\]]({page})\n\n[Tasks](v-1)\n\nSee @[Road \\[map\\]]({page})\n")
    );
}

#[test]
fn page_mentions_print_as_an_at_sign_and_a_link_to_the_page() {
    assert_eq!(
        inline(json!([
            { "insert": "See " },
            { "insert": "$", "attributes": { "mention": { "type": "page", "page_id": "p-1" } } },
            { "insert": " and " },
            { "insert": "@", "attributes": { "mention": { "type": "childPage", "page_id": "p-2" } } },
            { "insert": " and " },
            { "insert": "$", "attributes": { "mention": { "type": "page", "page_id": "p-3", "block_id": "b-9" } } },
            { "insert": " and " },
            { "insert": "$", "attributes": { "mention": { "type": "page", "page_id": "p-4", "data": { "title": "Row one" } } } }
        ])),
        "See @[Page](p-1) and @[Sub-page](subpage:p-2) and @[Page](p-3#b-9) and @[Row one](p-4)"
    );
}

#[test]
fn date_mentions_print_the_date_and_the_time_only_when_asked() {
    assert_eq!(
        inline(json!([
            { "insert": "$", "attributes": { "mention": { "type": "date", "date": "2026-01-02T00:00:00.000" } } },
            { "insert": " / " },
            { "insert": "$", "attributes": { "mention": { "type": "date", "date": "2026-01-02T09:30:00Z", "include_time": true } } },
            { "insert": " / " },
            { "insert": "$", "attributes": { "mention": { "type": "reminder", "date": "2026-03-04T10:00:00", "end": "2026-03-06T10:00:00" } } },
            { "insert": " / " },
            { "insert": "$", "attributes": { "mention": { "type": "date", "date": "next *week*" } } },
            { "insert": " / " },
            { "insert": "$", "attributes": { "mention": { "type": "date" } } }
        ])),
        "@[2026-01-02](date:2026-01-02) / @[2026-01-02 09:30 UTC](date:2026-01-02T09:30:00Z) / 2026-03-04 to 2026-03-06 / next \\*week\\* / <!-- mention: date -->"
    );
}

#[test]
fn person_and_external_link_mentions_print_the_name_and_what_they_point_at() {
    assert_eq!(
        inline(json!([
            { "insert": "@", "attributes": { "mention": { "type": "person", "person_id": "u-1", "person_name": "Ada Example" } } },
            { "insert": " " },
            { "insert": "@", "attributes": { "mention": { "type": "person", "person_id": "u-2" } } },
            { "insert": " " },
            { "insert": "$", "attributes": { "mention": { "type": "externalLink", "url": "https://x.example/a b", "link_name": "Site" } } },
            { "insert": " " },
            { "insert": "$", "attributes": { "mention": { "type": "externalLink", "url": "https://x.example/c" } } }
        ])),
        "@[Ada Example](person:u-1) @[u-2](person:u-2) @[Site](https://x.example/a%20b) @[https://x.example/c](https://x.example/c)"
    );
}

#[test]
fn unknown_mention_shows_its_label_or_is_named_in_a_comment() {
    assert_eq!(
        inline(json!([
            { "insert": "$", "attributes": { "mention": { "type": "future", "label": "Saved text" } } },
            { "insert": " " },
            { "insert": "$", "attributes": { "mention": { "type": "fu-->ture" } } },
            { "insert": " " },
            { "insert": "$", "attributes": { "mention": {} } }
        ])),
        "Saved text <!-- mention: fu-ture --> <!-- mention: unknown -->"
    );
}

#[test]
fn mention_keeps_the_marks_around_it() {
    assert_eq!(
        inline(json!([
            { "insert": "due ", "attributes": { "bold": true } },
            { "insert": "$", "attributes": { "bold": true, "mention": { "type": "date", "date": "2026-01-02" } } }
        ])),
        "**due @[2026-01-02](date:2026-01-02)**"
    );
}

#[test]
fn inline_formula_shows_the_formula_between_dollar_signs() {
    assert_eq!(
        inline(json!([
            { "insert": "Area " },
            { "insert": "$", "attributes": { "formula": "a^2*b" } }
        ])),
        "Area $a^2*b$"
    );
}

#[test]
fn underline_and_a_line_break_inside_a_block_use_html_tags() {
    assert_eq!(
        inline(json!([
            { "insert": "plain " },
            { "insert": "under", "attributes": { "underline": true } },
            { "insert": "\nnext <br> and <u> typed" }
        ])),
        "plain <u>under</u><br>next \\<br> and \\<u> typed"
    );
}

#[test]
fn colours_keep_the_text() {
    assert_eq!(
        inline(json!([
            { "insert": "red", "attributes": { "font_color": "0xffff0000", "bg_color": "0xff00ff00" } }
        ])),
        "red"
    );
}

#[test]
fn code_block_text_is_not_escaped_and_plain_text_language_is_left_out() {
    let code = rich(
        "code",
        json!({ "language": "text" }),
        json!([{ "insert": "# not a heading\nx = a * b[0]\n" }, { "insert": "- `y`" }]),
        vec![],
    );
    assert_eq!(
        render(vec![code]),
        "```\n# not a heading\nx = a * b[0]\n- `y`\n```\n"
    );
}

#[test]
fn code_block_that_holds_a_fence_gets_a_longer_fence() {
    let code = rich(
        "code",
        json!({ "language": "markdown" }),
        json!([{ "insert": "```rust\nfn main() {}\n```" }]),
        vec![],
    );
    assert_eq!(
        render(vec![code]),
        "````markdown\n```rust\nfn main() {}\n```\n````\n"
    );
}

#[test]
fn numbered_list_starts_at_its_stored_number() {
    let nodes = vec![
        rich(
            "numbered_list",
            json!({ "number": 4 }),
            json!([{ "insert": "four" }]),
            vec![],
        ),
        text("numbered_list", "five"),
    ];
    assert_eq!(render(nodes), "4. four\n5. five\n");
}

#[test]
fn empty_list_items_headings_and_quotes_keep_their_marker() {
    let nodes = vec![
        text("heading", ""),
        text("bulleted_list", ""),
        text("numbered_list", ""),
        text("todo_list", ""),
        text("quote", ""),
    ];
    assert_eq!(render(nodes), "#\n\n-\n\n1.\n\n- [ ]\n\n>\n");
}

#[test]
fn unknown_kind_is_named_and_its_children_are_still_shown() {
    let unknown = block(
        "ai_meeting",
        json!({}),
        vec![
            text("paragraph", "kept"),
            block("brand-->new", json!({}), vec![]),
        ],
    );
    assert_eq!(
        render(vec![unknown]),
        "<!-- unsupported block: ai_meeting -->\n\nkept\n\n<!-- unsupported block: brand-new -->\n"
    );
}

#[test]
fn unknown_kind_with_text_or_an_address_shows_them() {
    let nodes = vec![
        text("future_text", "still readable"),
        block(
            "future_embed",
            json!({ "url": "https://x.example/e", "name": "Embed" }),
            vec![],
        ),
    ];
    assert_eq!(
        render(nodes),
        "still readable\n\n[Embed](https://x.example/e)\n"
    );
}

#[test]
fn every_kind_doc_add_can_make_renders_without_a_placeholder() {
    let view = json!({ "view_id": "v-1" });
    let nodes = vec![
        text("paragraph", "text"),
        rich(
            "heading",
            json!({ "level": 1 }),
            json!([{ "insert": "h1" }]),
            vec![],
        ),
        rich(
            "heading",
            json!({ "level": 2 }),
            json!([{ "insert": "h2" }]),
            vec![],
        ),
        rich(
            "heading",
            json!({ "level": 3 }),
            json!([{ "insert": "h3" }]),
            vec![],
        ),
        text("bulleted_list", "bullet"),
        text("numbered_list", "number"),
        rich(
            "todo_list",
            json!({ "checked": false }),
            json!([{ "insert": "todo" }]),
            vec![],
        ),
        text("toggle_list", "toggle"),
        rich(
            "toggle_list",
            json!({ "level": 1 }),
            json!([{ "insert": "toggle h1" }]),
            vec![],
        ),
        rich(
            "toggle_list",
            json!({ "level": 2 }),
            json!([{ "insert": "toggle h2" }]),
            vec![],
        ),
        rich(
            "toggle_list",
            json!({ "level": 3 }),
            json!([{ "insert": "toggle h3" }]),
            vec![],
        ),
        text("quote", "quote"),
        rich(
            "callout",
            json!({ "icon": "📌" }),
            json!([{ "insert": "callout" }]),
            vec![],
        ),
        rich(
            "code",
            json!({ "language": "rust" }),
            json!([{ "insert": "fn f() {}" }]),
            vec![],
        ),
        rich(
            "code",
            json!({ "language": "mermaid" }),
            json!([{ "insert": "graph TD" }]),
            vec![],
        ),
        block("divider", json!({}), vec![]),
        block("math_equation", json!({ "formula": "x^2" }), vec![]),
        block("image", json!({ "url": "https://x.example/i.png" }), vec![]),
        block(
            "video",
            json!({ "url": "https://x.example/v.mp4", "name": "Clip" }),
            vec![],
        ),
        block(
            "file",
            json!({ "url": "https://x.example/f.pdf", "name": "Report" }),
            vec![],
        ),
        block(
            "link_preview",
            json!({ "url": "https://x.example" }),
            vec![],
        ),
        block(
            "multi_image",
            json!({ "images": [{ "url": "https://x.example/1.png" }] }),
            vec![],
        ),
        block("outline", json!({}), vec![]),
        block(
            "simple_table",
            json!({}),
            vec![row(vec![cell(vec![text("paragraph", "cell")])])],
        ),
        block(
            "simple_columns",
            json!({}),
            vec![block(
                "simple_column",
                json!({}),
                vec![text("paragraph", "column")],
            )],
        ),
        block("sub_page", view.clone(), vec![]),
        block("grid", view.clone(), vec![]),
        block("board", view.clone(), vec![]),
        block("calendar", view.clone(), vec![]),
        rich(
            "paragraph",
            json!({}),
            json!([
                { "insert": "$", "attributes": { "mention": { "type": "page", "page_id": "p-1" } } },
                { "insert": "$", "attributes": { "mention": { "type": "date", "date": "2026-01-02" } } },
                { "insert": "$", "attributes": { "formula": "a^2" } }
            ]),
            vec![],
        ),
    ];
    let markdown = render(nodes);
    assert!(!markdown.contains("unsupported block"), "{markdown}");
    assert!(
        !markdown.contains('$') || markdown.contains("$a^2$"),
        "{markdown}"
    );
    for expected in [
        "toggle h3",
        "> 📌 callout",
        "| cell |",
        "column",
        "[Sub-page](v-1)",
        "[Calendar database](v-1)",
        "@[Page](p-1)@[2026-01-02](date:2026-01-02)$a^2$",
        "<!-- outline:",
    ] {
        assert!(
            markdown.contains(expected),
            "missing {expected} in:\n{markdown}"
        );
    }
}

#[test]
fn nested_list_is_followed_by_one_blank_line_and_no_more() {
    let list = rich(
        "bulleted_list",
        json!({}),
        json!([{ "insert": "item" }]),
        vec![
            text("bulleted_list", "sub one"),
            text("bulleted_list", "sub two"),
        ],
    );
    assert_eq!(
        render(vec![
            list,
            text("bulleted_list", "next"),
            text("paragraph", "after")
        ]),
        "- item\n  - sub one\n  - sub two\n- next\n\nafter\n"
    );
}

#[test]
fn bold_that_ends_or_starts_with_italic_nests_the_marks() {
    assert_eq!(
        inline(json!([
            { "insert": "bold ", "attributes": { "bold": true } },
            { "insert": "italic", "attributes": { "bold": true, "italic": true } }
        ])),
        "**bold *italic***"
    );
    assert_eq!(
        inline(json!([
            { "insert": "both", "attributes": { "bold": true, "italic": true } },
            { "insert": " bold", "attributes": { "bold": true } }
        ])),
        "***both* bold**"
    );
}

#[test]
fn spaces_at_the_edge_of_a_mark_move_outside_it() {
    assert_eq!(
        inline(json!([
            { "insert": "a" },
            { "insert": " bold ", "attributes": { "bold": true } },
            { "insert": "b" },
            { "insert": "  ", "attributes": { "italic": true } },
            { "insert": "c" }
        ])),
        "a **bold** b  c"
    );
}

#[test]
fn one_link_over_several_marks_is_written_once() {
    assert_eq!(
        inline(json!([
            { "insert": "plain ", "attributes": { "href": "https://x.example/(a)" } },
            { "insert": "bold", "attributes": { "href": "https://x.example/(a)", "bold": true } }
        ])),
        "[plain **bold**](https://x.example/%28a%29)"
    );
}

#[test]
fn text_that_looks_like_a_block_marker_after_leading_spaces_is_escaped() {
    assert_eq!(
        inline(json!([{ "insert": "  # not a heading" }])),
        "  \\# not a heading"
    );
    assert_eq!(
        inline(json!([
            { "insert": " ", "attributes": { "bold": true } },
            { "insert": "- not a list" }
        ])),
        " \\- not a list"
    );
}

#[test]
fn a_very_long_run_of_marked_pieces_renders_in_linear_time() {
    let ops: Vec<DeltaOp> = (0..200_000)
        .map(|at| {
            let mut attributes = serde_json::Map::new();
            attributes.insert(
                if at % 2 == 0 { "bold" } else { "italic" }.to_string(),
                json!(true),
            );
            if at % 3 == 0 {
                attributes.insert("strikethrough".to_string(), json!(true));
            }
            DeltaOp::with_attributes(if at % 5 == 0 { " " } else { "x" }, attributes)
        })
        .collect();
    let started = Instant::now();
    let markdown = delta_to_markdown(&ops);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(markdown.matches('x').count(), 160_000);
}

#[test]
fn characters_that_start_markup_are_escaped_and_the_text_around_them_is_kept() {
    assert_eq!(
        inline(json!([{ "insert": "a\\b`c*d[e]f~g é*ü" }])),
        "a\\\\b\\`c\\*d\\[e\\]f\\~g é\\*ü"
    );
    assert_eq!(
        inline(json!([{ "insert": "x <u>a</u> <br> <b> 1 < 2 <" }])),
        "x \\<u>a\\</u> \\<br> <b> 1 < 2 <"
    );
    assert_eq!(
        inline(json!([{ "insert": "one\r\ntwo\rthree" }])),
        "one<br>twothree"
    );
}

#[test]
fn a_number_with_a_dot_and_a_block_marker_are_escaped_only_at_the_start_of_the_text() {
    let shown = |text: &str| inline(json!([{ "insert": text }]));
    assert_eq!(shown("12. twelve"), "12\\. twelve");
    assert_eq!(shown("12 twelve"), "12 twelve");
    assert_eq!(shown("12"), "12");
    assert_eq!(shown("> quote"), "\\> quote");
    assert_eq!(shown("$$"), "\\$$");
    assert_eq!(shown("-"), "\\-");
    assert_eq!(shown("--"), "\\--");
    assert_eq!(shown("-x"), "-x");
    assert_eq!(shown("* star"), "\\* star");
    assert_eq!(shown("x # 1. - > $"), "x # 1. - > $");
    assert_eq!(
        inline(json!([{ "insert": "x", "attributes": { "bold": true } }, { "insert": "# 1. -" }])),
        "**x**# 1. -"
    );
}

#[test]
fn text_held_in_the_block_itself_is_shown_only_when_every_piece_is_well_formed() {
    let held = |delta: Value| block("paragraph", json!({ "delta": delta }), vec![]);
    assert_eq!(
        render(vec![
            held(json!([{ "insert": "kept", "attributes": { "bold": true }, "extra": 1 }])),
            held(json!([{ "insert": "plain", "attributes": null }])),
            held(json!([{ "insert": "good" }, { "insert": 5 }])),
            held(json!([{ "attributes": { "bold": true } }])),
            held(json!("text")),
            held(json!({ "insert": "text" })),
            text("paragraph", "end"),
        ]),
        "**kept**\n\nplain\n\nend\n"
    );
}

#[test]
fn nested_blocks_keep_the_prefix_of_every_level_and_top_level_text_has_none() {
    assert_eq!(
        render(vec![
            text("paragraph", "top"),
            rich(
                "quote",
                json!({}),
                json!([{ "insert": "outer" }]),
                vec![rich(
                    "bulleted_list",
                    json!({}),
                    json!([{ "insert": "item" }]),
                    vec![text("paragraph", "inner"), text("paragraph", "")],
                )],
            ),
        ]),
        "top\n\n> outer\n>\n> - item\n>   inner\n"
    );
}

#[test]
fn a_list_marker_after_a_line_break_in_a_paragraph_is_escaped() {
    assert_eq!(
        render(vec![text("paragraph", "x\n- y\n  1. z\n+ w")]),
        "x<br>\\- y<br>  1\\. z<br>\\+ w\n"
    );
    let table = block(
        "simple_table",
        json!({}),
        vec![row(vec![cell(vec![text("paragraph", "x\n- [ ] y")])])],
    );
    assert_eq!(render(vec![table]), "| x<br>\\- \\[ \\] y |\n| --- |\n");
}

#[test]
fn simple_table_cell_shows_its_todos_and_numbered_items() {
    let table = block(
        "simple_table",
        json!({}),
        vec![row(vec![cell(vec![
            text("todo_list", "a"),
            rich(
                "todo_list",
                json!({ "checked": true }),
                json!([{ "insert": "b" }]),
                vec![],
            ),
            text("numbered_list", "c"),
        ])])],
    );
    assert_eq!(
        render(vec![table]),
        "| - [ ] a<br>- [x] b<br>1. c |\n| --- |\n"
    );
}
