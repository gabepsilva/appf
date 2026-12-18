use std::time::{Duration, Instant};

use appf_core::delta::DeltaOp;
use appf_core::markdown::{parse_markdown_to_blocks, parse_rich_text};
use appf_core::render::delta_to_markdown;
use serde_json::{json, Map};

type Run = (String, bool, bool);

fn parsed(markdown: &str) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for op in parse_rich_text(markdown) {
        let has = |key: &str| {
            op.attributes
                .as_ref()
                .is_some_and(|attributes| attributes.get(key) == Some(&json!(true)))
        };
        let (bold, italic) = (has("bold"), has("italic"));
        match out.last_mut() {
            Some(last) if (last.1, last.2) == (bold, italic) => last.0.push_str(&op.insert),
            _ => out.push((op.insert.clone(), bold, italic)),
        }
    }
    out
}

fn run(text: &str, bold: bool, italic: bool) -> Run {
    (text.to_string(), bold, italic)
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

#[test]
fn single_underscores_make_italic_and_double_underscores_make_bold() {
    assert_eq!(
        parsed("One *star* and _under_ and __bold under__."),
        vec![
            run("One ", false, false),
            run("star", false, true),
            run(" and ", false, false),
            run("under", false, true),
            run(" and ", false, false),
            run("bold under", true, false),
            run(".", false, false),
        ]
    );
    assert_eq!(
        parsed("agreed on a _plan_."),
        vec![
            run("agreed on a ", false, false),
            run("plan", false, true),
            run(".", false, false),
        ]
    );
}

#[test]
fn triple_underscores_make_bold_italic_and_marks_nest() {
    assert_eq!(parsed("___both___"), vec![run("both", true, true)]);
    assert_eq!(
        parsed("_a __b__ c_"),
        vec![
            run("a ", false, true),
            run("b", true, true),
            run(" c", false, true)
        ]
    );
    assert_eq!(
        parsed("__a *b* c__"),
        vec![
            run("a ", true, false),
            run("b", true, true),
            run(" c", true, false)
        ]
    );
}

#[test]
fn underscores_inside_words_and_with_spaces_around_stay_text() {
    for text in [
        "snake_case_name",
        "a_b_c and d_e",
        "keep 2_000_000 as it is",
        "a _ b _ c",
        "path/to/my_file_v2.txt",
        "__init__.py",
        "_",
        "__",
        "___",
        "____",
    ] {
        let parsed = parsed(text);
        let expected = if text == "__init__.py" {
            vec![run("init", true, false), run(".py", false, false)]
        } else {
            vec![run(text, false, false)]
        };
        assert_eq!(parsed, expected, "markdown: {text}");
    }
}

#[test]
fn an_escaped_underscore_is_text() {
    assert_eq!(parsed(r"\_plan\_"), vec![run("_plan_", false, false)]);
    assert_eq!(parsed(r"\_\_bold\_\_"), vec![run("__bold__", false, false)]);
}

#[test]
fn underscores_that_could_mark_emphasis_are_escaped_on_export_and_come_back_as_text() {
    for text in [
        "_plan_",
        "__bold__",
        "a _b_ c",
        "_lead",
        "trail_",
        "__init__.py",
        "snake_case_name",
        "_",
        "x _ y",
    ] {
        let markdown = delta_to_markdown(&[op(text, &[])]);
        assert_eq!(
            parsed(&markdown),
            vec![run(text, false, false)],
            "text: {text}, markdown: {markdown}"
        );
    }
}

#[test]
fn underscores_inside_a_word_are_not_escaped_on_export() {
    assert_eq!(
        delta_to_markdown(&[op("snake_case_name", &[])]),
        "snake_case_name"
    );
    assert_eq!(delta_to_markdown(&[op("_plan_", &[])]), r"\_plan\_");
}

#[test]
fn underscores_next_to_other_marks_come_back_as_text() {
    let ops = vec![op("x", &["bold"]), op("_y_", &[]), op("z", &["italic"])];
    let markdown = delta_to_markdown(&ops);
    assert_eq!(
        parsed(&markdown),
        vec![
            run("x", true, false),
            run("_y_", false, false),
            run("z", false, true)
        ],
        "markdown: {markdown}"
    );
}

#[test]
fn many_unclosed_underscores_parse_in_linear_time() {
    for markdown in [
        "_a ".repeat(100_000),
        "__a ".repeat(100_000),
        "_".repeat(200_000),
        "_a __b ".repeat(50_000),
    ] {
        let started = Instant::now();
        let ops = parse_rich_text(&markdown);
        assert!(!ops.is_empty());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "took {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn a_line_starting_with_a_plus_and_a_space_is_a_bulleted_item() {
    let blocks = parse_markdown_to_blocks("+ Plus\n- Item\n* Star\n  + Inner\n", None);
    let kinds: Vec<&str> = blocks.iter().map(|block| block.ty.as_str()).collect();
    assert_eq!(kinds, ["bulleted_list", "bulleted_list", "bulleted_list"]);
    assert_eq!(blocks[0].data["delta"], json!([{"insert": "Plus"}]));
    assert_eq!(blocks[2].children[0].ty, "bulleted_list");
    assert_eq!(
        blocks[2].children[0].data["delta"],
        json!([{"insert": "Inner"}])
    );
}

#[test]
fn a_plus_without_a_space_after_it_stays_text() {
    let blocks = parse_markdown_to_blocks("+1 for this\n", None);
    assert_eq!(blocks[0].ty, "paragraph");
    assert_eq!(blocks[0].data["delta"], json!([{"insert": "+1 for this"}]));
}

#[test]
fn a_paragraph_that_starts_with_a_plus_is_escaped_on_export_and_stays_a_paragraph() {
    let markdown = delta_to_markdown(&[op("+ Plus", &[])]);
    let blocks = parse_markdown_to_blocks(&markdown, None);
    assert_eq!(blocks[0].ty, "paragraph", "markdown: {markdown}");
    assert_eq!(blocks[0].data["delta"], json!([{"insert": "+ Plus"}]));
}

#[test]
fn an_underscore_inside_a_code_span_does_not_close_an_italic() {
    assert_eq!(
        parse_rich_text("_a `b_` c_"),
        vec![
            op("a ", &["italic"]),
            op("b_", &["italic", "code"]),
            op(" c", &["italic"]),
        ]
    );
    assert_eq!(
        parse_rich_text("__a `b__` c__"),
        vec![
            op("a ", &["bold"]),
            op("b__", &["bold", "code"]),
            op(" c", &["bold"]),
        ]
    );
    assert_eq!(
        parse_rich_text("_a `b_` c"),
        vec![op("_a ", &[]), op("b_", &["code"]), op(" c", &[])]
    );
}

#[test]
fn an_underscore_inside_a_link_does_not_close_an_italic() {
    let mut href = Map::new();
    href.insert("href".to_string(), json!("http://a/b_"));
    assert_eq!(
        parse_rich_text("_x [l](http://a/b_) y"),
        vec![
            op("_x ", &[]),
            DeltaOp::with_attributes("l", href.clone()),
            op(" y", &[])
        ]
    );
    let mut labelled = Map::new();
    labelled.insert("href".to_string(), json!("http://a"));
    assert_eq!(
        parse_rich_text("_x [l_ m](http://a) y"),
        vec![
            op("_x ", &[]),
            DeltaOp::with_attributes("l_ m", labelled.clone()),
            op(" y", &[])
        ]
    );
    let mut italic_link = labelled.clone();
    italic_link.insert("italic".to_string(), json!(true));
    assert_eq!(
        parse_rich_text("[_l_](http://a)"),
        vec![DeltaOp::with_attributes("l", italic_link)]
    );
}

#[test]
fn many_underscores_before_code_spans_parse_in_linear_time() {
    for piece in ["_a `b_` ", "_a [b_](c_) ", "__a `b__` "] {
        let text = piece.repeat(50_000);
        let started = Instant::now();
        parse_rich_text(&text);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{piece:?} took {:?}",
            started.elapsed()
        );
    }
}
