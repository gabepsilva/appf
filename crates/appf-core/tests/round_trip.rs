use std::collections::HashMap;
use std::time::{Duration, Instant};

use appf_core::collab::{BlockEntry, Document};
use appf_core::delta::DeltaOp;
use appf_core::markdown::{paragraph_block, parse_markdown_to_blocks, parse_rich_text, Block};
use appf_core::render::{delta_to_markdown, document_to_markdown};
use serde_json::{json, Map, Value};

fn add(document: &mut Document, block: &Block) -> String {
    let id = format!("b{}", document.blocks.len());
    let children_key = format!("c-{id}");
    document.blocks.insert(
        id.clone(),
        BlockEntry {
            ty: block.ty.clone(),
            data: block.data.clone(),
            children: children_key.clone(),
            external_id: None,
        },
    );
    let child_ids: Vec<String> = block
        .children
        .iter()
        .map(|child| add(document, child))
        .collect();
    document.children_map.insert(children_key, child_ids);
    id
}

fn to_document(blocks: Vec<Block>) -> Document {
    let mut document = Document {
        page_id: String::new(),
        blocks: HashMap::new(),
        children_map: HashMap::new(),
        text_map: HashMap::new(),
    };
    let page = Block::with_children("page", json!({}), blocks);
    document.page_id = add(&mut document, &page);
    document
}

fn round_trip(markdown: &str) -> String {
    document_to_markdown(&to_document(parse_markdown_to_blocks(markdown, None)), None)
}

fn assert_comes_back(markdown: &str) {
    assert_eq!(round_trip(markdown), markdown);
}

fn op(text: &str, marks: &[&str]) -> DeltaOp {
    if marks.is_empty() {
        return DeltaOp::plain(text);
    }
    let mut attributes = Map::new();
    for mark in marks {
        attributes.insert((*mark).to_string(), json!(true));
    }
    DeltaOp::with_attributes(text, attributes)
}

fn marks_of(op: &DeltaOp) -> Vec<(String, Value)> {
    let mut marks: Vec<(String, Value)> = op
        .attributes
        .iter()
        .flatten()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    marks.sort_by(|a, b| a.0.cmp(&b.0));
    marks
}

fn merged(ops: &[DeltaOp]) -> Vec<(String, Vec<(String, Value)>)> {
    let mut out: Vec<(String, Vec<(String, Value)>)> = Vec::new();
    for op in ops {
        let marks = marks_of(op);
        match out.last_mut() {
            Some((text, last)) if *last == marks => text.push_str(&op.insert),
            _ => out.push((op.insert.clone(), marks)),
        }
    }
    out
}

#[test]
fn nested_list_comes_back_without_extra_blank_lines() {
    assert_comes_back("- item\n  - sub one\n  - sub two\n- next\n\nafter the list\n");
    assert_comes_back("1. one\n  1. inner\n  2. inner two\n2. two\n");
    assert_comes_back("- a\n  1. b\n    - [ ] c\n    - [x] d\n- e\n");
}

#[test]
fn bold_with_italic_at_its_end_comes_back_without_a_stray_star() {
    assert_comes_back("**bold *italic***\n");
    assert_comes_back("***both***\n");
    assert_comes_back("***italic* then bold**\n");
    assert_comes_back("**bold *italic* bold**\n");
    assert_comes_back("text **bold *italic*** text *italic* **bold**\n");
}

#[test]
fn every_order_of_plain_bold_italic_and_both_parses_back_to_the_same_pieces() {
    let kinds: [&[&str]; 4] = [&[], &["bold"], &["italic"], &["bold", "italic"]];
    let mut sequences: Vec<Vec<usize>> = (0..kinds.len()).map(|kind| vec![kind]).collect();
    let mut checked = 0;
    for _ in 0..4 {
        for sequence in &sequences {
            let ops: Vec<DeltaOp> = sequence
                .iter()
                .enumerate()
                .map(|(at, kind)| op(&format!("t{at}"), kinds[*kind]))
                .collect();
            let markdown = delta_to_markdown(&ops);
            assert_eq!(
                merged(&parse_rich_text(&markdown)),
                merged(&ops),
                "markdown: {markdown}"
            );
            checked += 1;
        }
        sequences = sequences
            .iter()
            .flat_map(|sequence| {
                (0..kinds.len())
                    .filter(|kind| sequence.last() != Some(kind))
                    .map(|kind| {
                        let mut longer = sequence.clone();
                        longer.push(kind);
                        longer
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    assert_eq!(checked, 4 + 12 + 36 + 108);
}

#[test]
fn strikethrough_underline_code_and_links_inside_bold_parse_back() {
    let samples: Vec<Vec<DeltaOp>> = vec![
        vec![op("a", &["bold"]), op("b", &["bold", "strikethrough"])],
        vec![
            op("a", &["underline"]),
            op("b", &["underline", "bold", "italic"]),
        ],
        vec![
            op("a", &["bold"]),
            op("b", &["bold", "code"]),
            op("c", &["bold"]),
        ],
        vec![op("x", &["strikethrough", "underline", "bold", "italic"])],
        vec![op("*", &["bold"])],
        vec![
            op("*", &["italic"]),
            op(" ", &[]),
            op("~", &["strikethrough"]),
        ],
    ];
    for ops in samples {
        let markdown = delta_to_markdown(&ops);
        assert_eq!(
            merged(&parse_rich_text(&markdown)),
            merged(&ops),
            "markdown: {markdown}"
        );
    }
}

#[test]
fn underline_tags_and_line_break_tags_parse_to_underline_and_a_line_break() {
    assert_eq!(
        merged(&parse_rich_text("a <u>b **c**</u><br>d<br/>e<br />f")),
        merged(&[
            op("a ", &[]),
            op("b ", &["underline"]),
            op("c", &["underline", "bold"]),
            op("\nd\ne\nf", &[]),
        ])
    );
    assert_eq!(
        merged(&parse_rich_text("\\<u>typed\\</u> \\<br> <u>open <b> </u")),
        merged(&[op("<u>typed</u> <br> <u>open <b> </u", &[])])
    );
    assert_comes_back("line one<br>line two with <u>underline</u>\n");
    assert_comes_back("typed \\<br> and \\<u>tag\\</u>\n");
}

#[test]
fn empty_items_headings_and_quotes_come_back() {
    assert_comes_back("-\n");
    assert_comes_back("1.\n");
    assert_comes_back("- [ ]\n");
    assert_comes_back("- [x]\n");
    assert_comes_back("##\n");
    assert_comes_back(">\n");
    assert_comes_back("- a\n-\n- c\n");
}

#[test]
fn text_that_only_looks_like_an_empty_item_stays_text() {
    assert_comes_back("\\-\n");
    assert_comes_back("1\\.\n");
    assert_comes_back("\\#\n");
    assert_comes_back("\\>\n");
    assert_comes_back("- \\[ \\]\n");
    let blocks = parse_markdown_to_blocks("#hashtag\n-dash\n1.5\n12345678901.\n", None);
    assert!(blocks.iter().all(|block| block.ty == "paragraph"));
}

#[test]
fn upper_case_x_checks_a_to_do() {
    let blocks = parse_markdown_to_blocks("- [X] done\n", None);
    assert_eq!(blocks[0].ty, "todo_list");
    assert_eq!(blocks[0].data["checked"], true);
    assert_eq!(blocks[0].data["delta"][0]["insert"], "done");
}

#[test]
fn quote_lines_split_by_a_bare_marker_come_back_without_an_empty_quote() {
    let blocks = parse_markdown_to_blocks("> one\n>\n> two\n\n>\n\nend\n", None);
    let kinds: Vec<(&str, &str)> = blocks
        .iter()
        .map(|block| {
            (
                block.ty.as_str(),
                block.data["delta"][0]["insert"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("quote", "one"),
            ("quote", "two"),
            ("quote", ""),
            ("paragraph", "end")
        ]
    );
}

#[test]
fn code_blocks_come_back_with_and_without_a_language() {
    assert_comes_back("```rust\nfn main() {\n    let x = a * b[0];\n}\n```\n");
    assert_comes_back("```\n# plain\n\n- text\n```\n");
    assert_comes_back("- item\n  ```python\n  print(1)\n  ```\n- next\n");
}

#[test]
fn longer_fence_keeps_a_shorter_fence_inside_the_code() {
    let markdown = "````markdown\n```rust\nfn main() {}\n```\n````\n\nafter\n";
    let blocks = parse_markdown_to_blocks(markdown, None);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0].ty, "code");
    assert_eq!(blocks[0].data["language"], "markdown");
    assert_eq!(
        blocks[0].data["delta"][0]["insert"],
        "```rust\nfn main() {}\n```"
    );
    assert_comes_back(markdown);
}

#[test]
fn links_with_brackets_and_spaces_in_the_address_come_back_whole() {
    let ops = vec![DeltaOp::with_attributes(
        "wiki",
        Map::from_iter([("href".to_string(), json!("https://x.example/A_(b) c"))]),
    )];
    let markdown = delta_to_markdown(&ops);
    assert_eq!(markdown, "[wiki](https://x.example/A_%28b%29%20c)");
    let back = parse_rich_text(&markdown);
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].insert, "wiki");
    assert_comes_back("[wiki](https://x.example/A_%28b%29%20c) and text\n");
}

#[test]
fn a_varied_document_comes_back_the_same() {
    let markdown = "\
# Title

## Section *one*

A paragraph with **bold**, *italic*, ***both***, **bold *italic***, ~~struck~~,
`code`, <u>underline</u> and a [link](https://x.example/page).
";
    let markdown = markdown.replace(",\n`code`", ", `code`");
    let rest = "\
- bullet one
  - nested bullet
    - deep bullet
  - nested again
- bullet two

1. first
2. second
  1. inner first
  2. inner second
3. third

- [ ] open task
- [x] done task
  - [ ] sub task

> a quote with **bold**

```rust
fn main() {
    println!(\"*not italic*\");
}
```

| Name | Value |
| --- | --- |
| **a** | 1 |
| b\\|c | `2` |

![a picture](https://x.example/p.png)

$$
E = mc^2
$$

***

Last line with \\*stars\\* and \\[brackets\\].
";
    let whole = format!("{markdown}\n{rest}");
    assert_comes_back(&whole);
}

#[test]
fn a_second_round_trip_changes_nothing_more() {
    let loose = "\
Intro
* star bullet
    * four space nested

+ not a bullet
1. one

2. two
> quote
```
code
```
**bold***italic*  trailing
| a | b |
|---|:-:|
| 1 | 2 |
";
    let once = round_trip(loose);
    assert_eq!(round_trip(&once), once);
}

#[test]
fn many_unclosed_underline_tags_and_star_runs_parse_in_linear_time() {
    for piece in ["<u>a ", "***a ", "**a*** ", "***a* ", "<br", "*a***b "] {
        let text = piece.repeat(50_000);
        let started = Instant::now();
        let ops = parse_rich_text(&text);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{piece:?} took {:?}",
            started.elapsed()
        );
        assert!(!ops.is_empty());
    }
    let mut closed = "<u>".repeat(50_000);
    closed.push_str("x</u>");
    let started = Instant::now();
    let ops = parse_rich_text(&closed);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!ops.is_empty());
}

fn parsed(markdown: &str) -> Value {
    serde_json::to_value(parse_markdown_to_blocks(markdown, None)).unwrap()
}

#[test]
fn text_between_marks_keeps_backslashes_lone_marker_characters_and_wide_characters() {
    let plain = "a\\b ! c ~ d < e é 😀 \\";
    assert_eq!(parse_rich_text(plain), vec![DeltaOp::plain(plain)]);
    assert_eq!(
        parse_rich_text("é\\*ü **😀 !** ~x"),
        vec![
            DeltaOp::plain("é*ü "),
            op("😀 !", &["bold"]),
            DeltaOp::plain(" ~x"),
        ]
    );
}

#[test]
fn a_heading_or_list_item_with_an_image_keeps_the_text_before_it_and_holds_the_rest_as_children() {
    let rest = json!([
        {"type": "image", "data": {"caption": "p", "url": "https://example.com/p.png"}},
        {"type": "paragraph", "data": {"delta": [{"insert": " b"}]}}
    ]);
    for (line, ty, data) in [
        (
            "## *a* ![p](https://example.com/p.png) b",
            "heading",
            json!({"level": 2}),
        ),
        (
            "- [x] *a* ![p](https://example.com/p.png) b",
            "todo_list",
            json!({"checked": true}),
        ),
        (
            "- *a* ![p](https://example.com/p.png) b",
            "bulleted_list",
            json!({}),
        ),
        (
            "1. *a* ![p](https://example.com/p.png) b",
            "numbered_list",
            json!({"number": 1}),
        ),
        (
            "> *a* ![p](https://example.com/p.png) b",
            "quote",
            json!({}),
        ),
    ] {
        let mut data = data;
        data["delta"] = json!([
            {"attributes": {"italic": true}, "insert": "a"},
            {"insert": " "}
        ]);
        assert_eq!(
            parsed(line),
            json!([{"type": ty, "data": data, "children": rest}]),
            "{line}"
        );
    }
    assert_eq!(
        parsed("# ![p](https://example.com/p.png)"),
        json!([{
            "type": "heading",
            "data": {"level": 1, "delta": [{"insert": ""}]},
            "children": [
                {"type": "image", "data": {"caption": "p", "url": "https://example.com/p.png"}}
            ]
        }])
    );
}

#[test]
fn a_formula_on_one_line_runs_from_the_first_pair_of_dollars_to_the_last() {
    let formula = |text: &str| json!([{"type": "math_equation", "data": {"formula": text}}]);
    assert_eq!(parsed("  $$a$$b$$  "), formula("a$$b"));
    assert_eq!(parsed("$$$$$"), formula("$"));
    assert_eq!(parsed("$$ x\r $$"), formula(" x\r "));
    for text in ["$$$$", "$$$", "$$a$", "a$$b$$"] {
        assert_eq!(
            parsed(text),
            json!([{"type": "paragraph", "data": {"delta": [{"insert": text}]}}]),
            "{text}"
        );
    }
}

#[test]
fn a_numbered_item_may_start_with_a_digit_of_another_script() {
    for line in ["٣. three", "३٣3. three"] {
        assert_eq!(
            parsed(line),
            json!([{"type": "numbered_list", "data": {"number": 1, "delta": [{"insert": "three"}]}}]),
            "{line}"
        );
    }
    for line in ["Ⅲ. three", "½. three"] {
        assert_eq!(parsed(line)[0]["type"], "paragraph", "{line}");
    }
}

#[test]
fn a_fence_that_never_closes_is_a_code_block_only_when_a_line_follows_it() {
    assert_eq!(parsed("```rust"), json!([]));
    assert_eq!(parsed("  ```rust\n"), json!([]),);
    assert_eq!(
        parsed("```\n\n"),
        json!([{"type": "code", "data": {"language": "text", "delta": [{"insert": ""}]}}])
    );
    assert_eq!(
        parsed("- item\n  ```rust\n  a\n\n   b"),
        json!([{
            "type": "bulleted_list",
            "data": {"delta": [{"insert": "item"}]},
            "children": [
                {"type": "code", "data": {"language": "rust", "delta": [{"insert": "a\n\n b"}]}}
            ]
        }])
    );
    assert_eq!(
        parsed("```\n```\n```\nx"),
        json!([
            {"type": "code", "data": {"language": "text", "delta": [{"insert": ""}]}},
            {"type": "code", "data": {"language": "text", "delta": [{"insert": "x"}]}}
        ])
    );
}

#[test]
fn a_formula_block_keeps_its_lines_and_drops_the_indent_of_its_opening_line() {
    assert_eq!(
        parsed("  $$\n  a\n\n   b\nc\n  $$\nafter"),
        json!([
            {"type": "math_equation", "data": {"formula": "a\n\n b\nc"}},
            {"type": "paragraph", "data": {"delta": [{"insert": "after"}]}}
        ])
    );
    assert_eq!(
        parsed("$$"),
        json!([{"type": "math_equation", "data": {"formula": ""}}])
    );
    assert_eq!(
        parsed("$$\n"),
        json!([{"type": "math_equation", "data": {"formula": ""}}])
    );
    assert_eq!(
        parsed("$$\n\n"),
        json!([{"type": "math_equation", "data": {"formula": ""}}])
    );
}

fn numbers(markdown: &str) -> Vec<Value> {
    fn walk(blocks: &Value, out: &mut Vec<Value>) {
        for block in blocks.as_array().into_iter().flatten() {
            if block["type"] == "numbered_list" {
                out.push(block["data"]["number"].clone());
            }
            walk(&block["children"], out);
        }
    }
    let mut out = Vec::new();
    walk(&parsed(markdown), &mut out);
    out
}

#[test]
fn a_numbered_list_keeps_its_start_number_as_the_web_app_stores_a_pasted_one() {
    assert_eq!(numbers("5. Item"), [json!(5)]);
    assert_eq!(numbers("1. a\n2. b\n3. c"), [json!(1), json!(2), json!(3)]);
    assert_eq!(numbers("1. a\n1. b\n1. c"), [json!(1), json!(2), json!(3)]);
    assert_eq!(numbers("7. a\n\n2. b"), [json!(7), json!(8)]);
    assert_eq!(numbers("3."), [json!(3)]);
    assert_eq!(numbers("0. zero"), [json!(0)]);
}

#[test]
fn a_new_numbered_list_starts_again_from_its_own_first_number() {
    assert_eq!(
        numbers("4. a\n5. b\n\ntext\n\n9. c\n- bullet\n2. d"),
        [json!(4), json!(5), json!(9), json!(2)]
    );
    assert_eq!(
        numbers("3. a\n   6. inner\n   1. inner\n4. b"),
        [json!(3), json!(6), json!(7), json!(4)]
    );
}

#[test]
fn a_numbered_list_comes_back_with_its_start_number() {
    assert_comes_back("5. five\n6. six\n");
}

#[test]
fn an_image_without_alt_text_stores_no_caption_as_a_new_image_of_the_web_app() {
    let image = json!({"type": "image", "data": {"url": "https://example.com/a.png"}});
    assert_eq!(parsed("![](https://example.com/a.png)"), json!([image]));
    assert_eq!(
        parsed("text ![](https://example.com/a.png)"),
        json!([
            {"type": "paragraph", "data": {"delta": [{"insert": "text "}]}},
            image
        ])
    );
    assert_eq!(
        parsed("![a picture](https://example.com/a.png)"),
        json!([{"type": "image", "data": {"url": "https://example.com/a.png", "caption": "a picture"}}])
    );
    assert_comes_back("![](https://example.com/a.png)\n");
}

fn text_of(block: &Block) -> String {
    block.data["delta"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|op| op["insert"].as_str())
        .collect()
}

fn kinds_of(blocks: &[Block]) -> Vec<(String, String)> {
    blocks
        .iter()
        .map(|block| (block.ty.clone(), text_of(block)))
        .collect()
}

fn kinds(markdown: &str) -> Vec<(String, String)> {
    kinds_of(&parse_markdown_to_blocks(markdown, None))
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(ty, text)| (ty.to_string(), text.to_string()))
        .collect()
}

fn first_body_cell(markdown: &str) -> Vec<Block> {
    let blocks = parse_markdown_to_blocks(markdown, None);
    assert_eq!(blocks[0].ty, "simple_table", "{blocks:?}");
    blocks[0].children[1].children[0].children.clone()
}

#[test]
fn a_table_cell_with_todos_between_line_breaks_parses_to_todo_blocks() {
    let cell = first_body_cell("| A |\n| --- |\n| - [ ]<br>- [x] done<br>- [ ] |\n");
    assert_eq!(
        kinds_of(&cell),
        pairs(&[("todo_list", ""), ("todo_list", "done"), ("todo_list", "")])
    );
    assert_eq!(cell[1].data["checked"], true);
}

#[test]
fn a_table_cell_with_bullets_and_numbers_parses_to_list_blocks() {
    let cell = first_body_cell("| A |\n| --- |\n| before<br>- one<br>2. two<br>after |\n");
    assert_eq!(
        kinds_of(&cell),
        pairs(&[
            ("paragraph", "before"),
            ("bulleted_list", "one"),
            ("numbered_list", "two"),
            ("paragraph", "after"),
        ])
    );
}

#[test]
fn an_escaped_dash_after_a_line_break_in_a_cell_stays_text() {
    let cell = first_body_cell("| A |\n| --- |\n| x<br>\\- y |\n");
    assert_eq!(kinds_of(&cell), pairs(&[("paragraph", "x\n- y")]));
}

#[test]
fn a_line_break_inside_inline_code_in_a_cell_does_not_split_it() {
    let cell = first_body_cell("| A |\n| --- |\n| `a<br>- b` |\n");
    assert_eq!(cell.len(), 1);
    assert_eq!(cell[0].ty, "paragraph");
    assert_eq!(text_of(&cell[0]), "a<br>- b");
}

#[test]
fn todos_in_a_table_cell_come_back() {
    assert_comes_back("| A | B |\n| --- | --- |\n| Work | - [ ]<br>- [x] done<br>1. one |\n");
}

#[test]
fn a_heading_keeps_a_no_break_space_at_its_end() {
    assert_eq!(
        kinds("#### h-nbsp:\u{a0}\n"),
        pairs(&[("heading", "h-nbsp:\u{a0}")])
    );
    assert_eq!(kinds("#\u{a0}x\n"), pairs(&[("paragraph", "#\u{a0}x")]));
}

#[test]
fn a_list_item_keeps_spaces_and_no_break_spaces_at_its_end() {
    assert_eq!(
        kinds("- li-space: \n- li-nbsp:\u{a0}\n- [ ] todo \n1. new reports: \n> quote \n"),
        pairs(&[
            ("bulleted_list", "li-space: "),
            ("bulleted_list", "li-nbsp:\u{a0}"),
            ("todo_list", "todo "),
            ("numbered_list", "new reports: "),
            ("quote", "quote "),
        ])
    );
}

#[test]
fn a_line_of_only_a_no_break_space_is_a_paragraph() {
    assert_eq!(
        kinds("before\n\n\u{a0}\n\nafter\n"),
        pairs(&[
            ("paragraph", "before"),
            ("paragraph", "\u{a0}"),
            ("paragraph", "after"),
        ])
    );
}

#[test]
fn a_line_of_spaces_and_tabs_is_still_blank() {
    assert_eq!(
        kinds("before\r\n \t \r\nafter\r\n"),
        pairs(&[("paragraph", "before"), ("paragraph", "after")])
    );
}

#[test]
fn a_spacer_paragraph_of_a_no_break_space_comes_back() {
    assert_comes_back("before\n\n\u{a0}\n\nafter\n");
}

#[test]
fn a_table_cell_keeps_a_no_break_space() {
    let cell = first_body_cell("| A |\n| --- |\n| x\u{a0} |\n");
    assert_eq!(kinds_of(&cell), pairs(&[("paragraph", "x\u{a0}")]));
}

#[test]
fn lines_without_a_blank_line_between_make_one_paragraph() {
    assert_eq!(
        kinds("first line\nsecond line\n\nthird\n"),
        pairs(&[
            ("paragraph", "first line\nsecond line"),
            ("paragraph", "third")
        ])
    );
    assert_comes_back("first line<br>second line\n");
}

#[test]
fn consecutive_quote_lines_make_one_quote() {
    assert_eq!(
        kinds("> quote one\n> quote two\n"),
        pairs(&[("quote", "quote one\nquote two")])
    );
}

#[test]
fn a_list_item_line_after_a_paragraph_starts_a_list() {
    assert_eq!(
        kinds("text\n- item\n- [ ] todo\n1. one\n"),
        pairs(&[
            ("paragraph", "text"),
            ("bulleted_list", "item"),
            ("todo_list", "todo"),
            ("numbered_list", "one"),
        ])
    );
}

#[test]
fn a_heading_line_after_a_paragraph_starts_a_heading() {
    assert_eq!(
        kinds("text\n# Title\nmore\n> quote\n---\n"),
        pairs(&[
            ("paragraph", "text"),
            ("heading", "Title"),
            ("paragraph", "more"),
            ("quote", "quote"),
            ("divider", ""),
        ])
    );
}

#[test]
fn the_first_child_line_of_a_list_item_stays_a_child() {
    let blocks = parse_markdown_to_blocks("- item\n  child\n  more\n- next\n", None);
    assert_eq!(
        kinds_of(&blocks),
        pairs(&[("bulleted_list", "item"), ("bulleted_list", "next")])
    );
    assert_eq!(
        kinds_of(&blocks[0].children),
        pairs(&[("paragraph", "child\nmore")])
    );
}

#[test]
fn a_table_cell_line_of_only_a_list_marker_stays_a_paragraph() {
    for marker in ["-", "+", "*", "1.", "2024."] {
        let cell = first_body_cell(&format!("| A |\n| --- |\n| {marker} |\n"));
        assert_eq!(kinds_of(&cell), pairs(&[("paragraph", marker)]), "{marker}");
        let cell = first_body_cell(&format!("| A |\n| --- |\n| x<br>{marker} |\n"));
        assert_eq!(
            kinds_of(&cell),
            pairs(&[("paragraph", &format!("x\n{marker}"))]),
            "{marker}"
        );
    }
}

#[test]
fn a_line_of_only_a_list_marker_outside_a_table_is_an_empty_item() {
    assert_eq!(
        kinds("-\n\n+\n\n1.\n"),
        pairs(&[
            ("bulleted_list", ""),
            ("bulleted_list", ""),
            ("numbered_list", ""),
        ])
    );
}

#[test]
fn a_marker_followed_only_by_spaces_or_tabs_gives_an_empty_heading_or_item() {
    assert_eq!(
        kinds("#   \n\n-   \n\n- [ ] \t\n\n1.\t \n"),
        pairs(&[
            ("heading", ""),
            ("bulleted_list", ""),
            ("todo_list", ""),
            ("numbered_list", ""),
        ])
    );
}

#[test]
fn each_line_of_an_indented_paragraph_keeps_its_own_indent() {
    assert_eq!(
        kinds("    a = 1\n    b = 2\n"),
        pairs(&[("paragraph", "    a = 1\n    b = 2")])
    );
    assert_eq!(
        kinds("a = 1\n    b = 2\n"),
        pairs(&[("paragraph", "a = 1\nb = 2")])
    );
}

fn page_of_paragraphs(texts: &[&str]) -> Document {
    to_document(texts.iter().map(|text| paragraph_block(text)).collect())
}

#[test]
fn an_empty_paragraph_prints_as_a_no_break_space_entity_line() {
    assert_eq!(
        document_to_markdown(&page_of_paragraphs(&["", "one", "", "two"]), None),
        "&nbsp;\n\none\n\n&nbsp;\n\ntwo\n"
    );
}

#[test]
fn a_no_break_space_entity_line_is_one_empty_paragraph() {
    assert_eq!(
        kinds("&nbsp;\n\none\n\n&nbsp;\n\ntwo\n"),
        pairs(&[
            ("paragraph", ""),
            ("paragraph", "one"),
            ("paragraph", ""),
            ("paragraph", "two"),
        ])
    );
    assert_eq!(
        kinds("one\n&nbsp;\ntwo\n"),
        pairs(&[
            ("paragraph", "one"),
            ("paragraph", ""),
            ("paragraph", "two")
        ])
    );
}

#[test]
fn empty_paragraphs_at_the_start_between_and_at_the_end_come_back() {
    assert_comes_back("&nbsp;\n\none\n\n&nbsp;\n\n&nbsp;\n\ntwo\n\n&nbsp;\n");
}

#[test]
fn an_empty_paragraph_under_a_list_item_comes_back_as_its_child() {
    let markdown = "- a\n  &nbsp;\n- b\n";
    let blocks = parse_markdown_to_blocks(markdown, None);
    assert_eq!(kinds_of(&blocks[0].children), pairs(&[("paragraph", "")]));
    assert_comes_back(markdown);
}

#[test]
fn a_paragraph_that_reads_nbsp_as_text_comes_back_as_that_text() {
    let markdown = document_to_markdown(&page_of_paragraphs(&["&nbsp;", "x"]), None);
    assert_eq!(markdown, "\\&nbsp;\n\nx\n");
    assert_eq!(
        kinds(&markdown),
        pairs(&[("paragraph", "&nbsp;"), ("paragraph", "x")])
    );
}

#[test]
fn a_page_of_only_its_empty_first_paragraph_prints_as_an_empty_page() {
    assert_eq!(document_to_markdown(&page_of_paragraphs(&[""]), None), "\n");
}

#[test]
fn an_empty_table_cell_still_prints_as_an_empty_cell() {
    assert_comes_back("| A | B |\n| --- | --- |\n| x |  |\n");
}

fn texts_of(markdown: &str) -> Vec<String> {
    parse_markdown_to_blocks(markdown, None)
        .iter()
        .map(|block| {
            block.data["delta"][0]["insert"]
                .as_str()
                .unwrap_or("")
                .to_string()
        })
        .collect()
}

#[test]
fn a_heading_and_a_numbered_item_keep_the_blanks_after_the_one_that_ends_the_marker() {
    assert_eq!(
        texts_of(
            "##  Action steps\n\n1.  lead number\n\n# \ttab head\n\n###   three\n\n2.\t\ttabs\n"
        ),
        vec![
            " Action steps",
            " lead number",
            "\ttab head",
            "  three",
            "\ttabs"
        ]
    );
    assert_eq!(
        texts_of("## Action steps\n\n1. lead number\n\n#\ttab head\n"),
        vec!["Action steps", "lead number", "tab head"]
    );
}

#[test]
fn every_kind_of_block_that_starts_with_a_blank_comes_back() {
    assert_comes_back(
        "##  Action steps\n\n1.  lead number\n\n-  lead bullet\n\n- [ ]  lead todo\n\n>  lead quote\n\n# \ttab head\n",
    );
}

#[test]
fn a_heading_and_a_numbered_item_of_only_blanks_are_empty() {
    let blocks = parse_markdown_to_blocks("##   \n\n1.   \n", None);
    assert_eq!(blocks[0].ty, "heading");
    assert_eq!(blocks[1].ty, "numbered_list");
    assert_eq!(texts_of("##   \n\n1.   \n"), vec!["", ""]);
}

#[test]
fn three_underscores_make_a_divider_also_right_after_text() {
    for markdown in ["___", "a\n___\nb"] {
        let kinds: Vec<String> = parse_markdown_to_blocks(markdown, None)
            .into_iter()
            .map(|block| block.ty)
            .collect();
        assert!(
            kinds.contains(&"divider".to_string()),
            "{markdown}: {kinds:?}"
        );
    }
    assert_eq!(round_trip("___"), "***\n");
}

#[test]
fn a_paragraph_that_reads_three_underscores_stays_text() {
    let written = document_to_markdown(&to_document(vec![paragraph_block("___")]), None);
    let blocks = parse_markdown_to_blocks(&written, None);
    assert_eq!(blocks.len(), 1, "{written}");
    assert_eq!(blocks[0].ty, "paragraph", "{written}");
}

fn links_of(markdown: &str) -> Vec<(String, String)> {
    parse_rich_text(markdown)
        .into_iter()
        .filter_map(|op| {
            let link = op.attributes.as_ref()?.get("href")?.as_str()?.to_string();
            Some((op.insert, link))
        })
        .collect()
}

#[test]
fn pairs_of_parentheses_belong_to_the_address_of_a_link() {
    for (written, address) in [
        ("(https://a.io/F_(m))", "https://a.io/F_(m)"),
        ("(https://a.io/F_(a_(b)))", "https://a.io/F_(a_(b))"),
        ("(<https://a.io/a_(b)>)", "https://a.io/a_(b)"),
        ("(<https://a.io/a)b>)", "https://a.io/a)b"),
        ("(https://a.io/a\\)b)", "https://a.io/a)b"),
        ("(https://a.io/a_%28b%29)", "https://a.io/a_%28b%29"),
        ("(https://a.io/plain)", "https://a.io/plain"),
    ] {
        assert_eq!(
            links_of(&format!("See [F]{written} now (really)")),
            [("F".to_string(), address.to_string())],
            "{written}"
        );
    }
}

#[test]
fn pairs_of_parentheses_belong_to_the_address_of_a_picture() {
    let blocks = parse_markdown_to_blocks("![pic](https://a.io/shot_(1).png)", None);
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].ty, "image");
    assert_eq!(blocks[0].data["url"], "https://a.io/shot_(1).png");
}

#[test]
fn an_address_whose_parentheses_do_not_pair_still_ends_at_the_first_one() {
    assert_eq!(
        links_of("[F](https://a.io/a_(b) and the rest"),
        [("F".to_string(), "https://a.io/a_(b".to_string())]
    );
}

#[test]
fn an_unpaired_parenthesis_leaves_the_next_link_alone() {
    let both = |first: &str, second: &str| {
        [
            ("a".to_string(), first.to_string()),
            ("b".to_string(), second.to_string()),
        ]
    };
    assert_eq!(
        links_of("(see [a](https://x.io/u(v) and [b](https://x.io/w))"),
        both("https://x.io/u(v", "https://x.io/w")
    );
    assert_eq!(links_of("([a](u(v),[b](w))"), both("u(v", "w"));
    assert_eq!(links_of("[a](<u) [b](w>)"), both("<u", "w>"));
    assert_eq!(
        links_of("([a](u(v) and more (really))"),
        [("a".to_string(), "u(v".to_string())]
    );
}

#[test]
fn the_backslash_at_the_end_of_a_path_belongs_to_the_path() {
    assert_eq!(
        links_of("(see [dir](C:\\dir\\))"),
        [("dir".to_string(), "C:\\dir\\".to_string())]
    );
}

#[test]
fn a_caption_that_ends_with_a_backslash_keeps_its_picture() {
    let blocks = parse_markdown_to_blocks("![a\\](https://a.io/u.png)", None);
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].ty, "image");
    assert_eq!(blocks[0].data["url"], "https://a.io/u.png");
}

#[test]
fn many_open_parentheses_are_read_in_a_moment() {
    let started = Instant::now();
    parse_rich_text(&"[a](".repeat(50_000));
    parse_rich_text(&format!("[a]({}", "(".repeat(100_000)));
    parse_rich_text(&"[a](x(y) ".repeat(50_000));
    parse_rich_text(&"@[a](://x(y) ".repeat(50_000));
    assert!(started.elapsed() < Duration::from_secs(5));
}

fn code_of(markdown: &str) -> Vec<(String, String, String)> {
    parse_markdown_to_blocks(markdown, None)
        .into_iter()
        .map(|block| {
            let language = block.data["language"].as_str().unwrap_or("").to_string();
            let text: String = block.data["delta"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|op| op["insert"].as_str())
                .collect();
            (block.ty, language, text)
        })
        .collect()
}

#[test]
fn a_tilde_fence_makes_the_code_block_that_a_backtick_fence_makes() {
    let backticks = code_of("before\n\n```js\nlet a = 1\n```\n\nafter");
    assert_eq!(backticks[1].0, "code");
    assert_eq!(
        code_of("before\n\n~~~js\nlet a = 1\n~~~\n\nafter"),
        backticks
    );
    assert_eq!(code_of("before\n~~~js\nlet a = 1\n~~~\nafter"), backticks);
}

#[test]
fn a_fence_ends_only_at_its_own_mark() {
    let tildes = code_of("~~~\n```\nx\n```\n~~~\n\nafter");
    assert_eq!(tildes[0].2, "```\nx\n```");
    assert_eq!(tildes.len(), 2);
    let backticks = code_of("```\n~~~\nx\n~~~\n```\n\nafter");
    assert_eq!(backticks[0].2, "~~~\nx\n~~~");
    assert_eq!(backticks.len(), 2);
}

#[test]
fn a_paragraph_that_reads_like_a_tilde_fence_stays_text() {
    let written = document_to_markdown(&to_document(vec![paragraph_block("~~~js")]), None);
    let blocks = parse_markdown_to_blocks(&written, None);
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].ty, "paragraph");
}

#[test]
fn a_backslash_at_the_end_of_a_line_is_a_line_break() {
    assert_eq!(texts_of("first\\\nsecond"), ["first\nsecond"]);
    assert_eq!(texts_of("first\\\\\nsecond"), ["first\\\nsecond"]);
    assert_eq!(texts_of("last\\"), ["last\\"]);
}
