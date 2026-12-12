use std::time::{Duration, Instant};

use appf_core::delta::DeltaOp;
use appf_core::markdown::parse_rich_text;
use appf_core::render::delta_to_markdown;
use serde_json::{json, Map};

type Run = (String, bool, bool);

const KINDS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];
const EDGE_TEXTS: [&str; 3] = ["a b", " c", "d "];

fn plain(text: &str) -> Run {
    (text.to_string(), false, false)
}

fn bold(text: &str) -> Run {
    (text.to_string(), true, false)
}

fn italic(text: &str) -> Run {
    (text.to_string(), false, true)
}

fn both(text: &str) -> Run {
    (text.to_string(), true, true)
}

fn merged(runs: &[Run]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for (text, bold, italic) in runs {
        match out.last_mut() {
            Some(last) if (last.1, last.2) == (*bold, *italic) => last.0.push_str(text),
            _ => out.push((text.clone(), *bold, *italic)),
        }
    }
    out
}

fn to_ops(runs: &[Run]) -> Vec<DeltaOp> {
    runs.iter()
        .map(|(text, bold, italic)| {
            let mut attributes = Map::new();
            if *bold {
                attributes.insert("bold".to_string(), json!(true));
            }
            if *italic {
                attributes.insert("italic".to_string(), json!(true));
            }
            if attributes.is_empty() {
                DeltaOp::plain(text.as_str())
            } else {
                DeltaOp::with_attributes(text.as_str(), attributes)
            }
        })
        .collect()
}

fn parsed(markdown: &str) -> Vec<Run> {
    let runs: Vec<Run> = parse_rich_text(markdown)
        .into_iter()
        .map(|op| {
            let has = |key: &str| {
                op.attributes
                    .as_ref()
                    .is_some_and(|attributes| attributes.get(key) == Some(&json!(true)))
            };
            (op.insert.clone(), has("bold"), has("italic"))
        })
        .collect();
    merged(&runs)
}

fn assert_parses(markdown: &str, expected: &[Run]) {
    assert_eq!(parsed(markdown), expected, "markdown: {markdown}");
}

fn starts_or_ends_with_space(text: &str) -> bool {
    text.starts_with(' ') || text.ends_with(' ')
}

fn emphasis_has_space_at_an_edge(runs: &[Run]) -> bool {
    let bold_edge = runs
        .chunk_by(|a, b| a.1 == b.1)
        .filter(|group| group[0].1)
        .map(|group| group.iter().map(|run| run.0.as_str()).collect::<String>())
        .any(|text| starts_or_ends_with_space(&text));
    let italic_edge = merged(runs)
        .iter()
        .any(|(text, _, italic)| *italic && starts_or_ends_with_space(text));
    bold_edge || italic_edge
}

fn marked_characters(runs: &[Run]) -> Vec<(char, Option<(bool, bool)>)> {
    runs.iter()
        .flat_map(|(text, bold, italic)| {
            text.chars()
                .map(|ch| (ch, (ch != ' ').then_some((*bold, *italic))))
        })
        .collect()
}

fn for_every_sequence(check: &mut impl FnMut(&[Run])) {
    fn extend(runs: &mut Vec<Run>, left: usize, check: &mut impl FnMut(&[Run])) {
        if left == 0 {
            return;
        }
        for (bold, italic) in KINDS {
            for text in EDGE_TEXTS {
                runs.push((text.to_string(), bold, italic));
                check(runs);
                extend(runs, left - 1, check);
                runs.pop();
            }
        }
    }
    extend(&mut Vec::new(), 4, check);
}

fn assert_parses_within_two_seconds(name: &str, markdown: &str) {
    let started = Instant::now();
    let ops = parse_rich_text(markdown);
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "{name:?} took {elapsed:?}"
    );
    assert!(!ops.is_empty());
}

#[test]
fn italic_around_bold_keeps_both_marks() {
    assert_parses("*a **b** c*", &[italic("a "), both("b"), italic(" c")]);
    assert_parses("*a **b***", &[italic("a "), both("b")]);
    assert_parses("***a** b*", &[both("a"), italic(" b")]);
    assert_parses("*a**b**c*", &[italic("a"), both("b"), italic("c")]);
    assert_parses(
        "*a **b** c **d** e*",
        &[
            italic("a "),
            both("b"),
            italic(" c "),
            both("d"),
            italic(" e"),
        ],
    );
    assert_parses("*a ***b*** c*", &[italic("a "), both("b"), italic(" c")]);
    assert_parses(
        "x *é **ü** ö* y",
        &[
            plain("x "),
            italic("é "),
            both("ü"),
            italic(" ö"),
            plain(" y"),
        ],
    );
}

#[test]
fn bold_around_italic_and_neighbours_parse_as_before() {
    assert_parses("***a***", &[both("a")]);
    assert_parses("**a *b* c**", &[bold("a "), both("b"), bold(" c")]);
    assert_parses("**a *b***", &[bold("a "), both("b")]);
    assert_parses("***a* b**", &[both("a"), bold(" b")]);
    assert_parses("*a* **b**", &[italic("a"), plain(" "), bold("b")]);
    assert_parses("*a***b**", &[italic("a"), bold("b")]);
    assert_parses("**a***b*", &[bold("a"), italic("b")]);
    assert_parses("*a****b****c*", &[italic("a"), both("b"), italic("c")]);
}

#[test]
fn a_bold_marker_without_its_close_does_not_open_bold_inside_italic() {
    assert_parses("*a **b* c", &[plain("*a *"), italic("b"), plain(" c")]);
    assert_parses("*a**b*", &[italic("a**b")]);
    assert_parses("*a ** b*", &[italic("a ** b")]);
    assert_parses("*a**", &[italic("a"), plain("*")]);
    assert_parses("*a **b** c", &[plain("*a "), bold("b"), plain(" c")]);
    assert_parses("***a** b", &[plain("*"), bold("a"), plain(" b")]);
    assert_parses(
        "***a** b *c* d",
        &[
            plain("*"),
            bold("a"),
            plain(" b "),
            italic("c"),
            plain(" d"),
        ],
    );
}

#[test]
fn a_star_with_spaces_on_both_sides_is_text() {
    assert_parses("2 * 3 * 4", &[plain("2 * 3 * 4")]);
    assert_parses("*2 * 3*", &[italic("2 * 3")]);
    assert_parses("**2 * 3**", &[bold("2 * 3")]);
    assert_parses(
        "*2 * **3** * 4*",
        &[italic("2 * "), both("3"), italic(" * 4")],
    );
}

#[test]
fn escaped_stars_never_open_or_close() {
    assert_parses("*a \\* b*", &[italic("a * b")]);
    assert_parses(
        "*a \\*\\* **b** \\* c*",
        &[italic("a ** "), both("b"), italic(" * c")],
    );
    assert_parses("*\\***b***", &[italic("*"), both("b")]);
}

#[test]
fn a_lone_star_closes_the_nearest_italic_unlike_commonmark() {
    assert_parses("*a *b* c*", &[italic("a "), plain("b"), italic(" c")]);
    assert_parses("**a *b**", &[bold("a *b")]);
}

#[test]
fn bold_markers_with_spaces_on_both_sides_still_pair_unlike_commonmark() {
    assert_parses("2 ** 3 ** 4", &[plain("2 "), bold(" 3 "), plain(" 4")]);
}

#[test]
fn stars_inside_code_and_link_targets_still_close_unlike_commonmark() {
    assert_parses("*a `*` b*", &[italic("a `"), plain("` b*")]);
    assert_parses("*a [b](x*y) c*", &[italic("a [b](x"), plain("y) c*")]);
    assert_parses("`*a **b** c*`", &[plain("*a **b** c*")]);
}

#[test]
fn italic_around_bold_works_inside_links_strikethrough_and_underline() {
    let inner = [italic("a "), both("b"), italic(" c")];
    assert_parses("[*a **b** c*](u)", &inner);
    assert_parses("~~*a **b** c*~~", &inner);
    assert_parses("<u>*a **b** c*</u>", &inner);
    assert_parses(
        "[*a **b*](u) **",
        &[plain("*a *"), italic("b"), plain(" **")],
    );
}

#[test]
fn every_sequence_of_bold_and_italic_runs_parses_back_unless_spaces_sit_at_an_emphasis_edge() {
    let mut checked = 0;
    for_every_sequence(&mut |runs| {
        if emphasis_has_space_at_an_edge(runs) {
            return;
        }
        let markdown = delta_to_markdown(&to_ops(runs));
        assert_eq!(parsed(&markdown), merged(runs), "markdown: {markdown}");
        checked += 1;
    });
    assert!(checked > 1_000, "checked {checked}");
}

#[test]
fn spaces_at_an_emphasis_edge_lose_only_the_marks_of_the_spaces() {
    let mut checked = 0;
    for_every_sequence(&mut |runs| {
        if !emphasis_has_space_at_an_edge(runs) {
            return;
        }
        let markdown = delta_to_markdown(&to_ops(runs));
        assert_eq!(
            marked_characters(&parsed(&markdown)),
            marked_characters(runs),
            "markdown: {markdown}"
        );
        checked += 1;
    });
    assert!(checked > 10_000, "checked {checked}");
}

#[test]
fn italic_written_around_bold_comes_back_after_one_export() {
    for markdown in ["*a **b** c*", "*a **b***", "***a** b*", "*a**b**c*"] {
        let first = delta_to_markdown(&parse_rich_text(markdown));
        assert_eq!(
            marked_characters(&parsed(&first)),
            marked_characters(&parsed(markdown)),
            "{markdown} became {first}"
        );
        assert_eq!(delta_to_markdown(&parse_rich_text(&first)), first);
    }
}

#[test]
fn repeated_star_patterns_parse_in_linear_time() {
    for piece in [
        "*a **b ",
        "*a **b** ",
        "**b** ",
        "***a** ",
        "***a** **b** ",
        " *** b ** ** ",
        "**** ",
        "** **",
        "*** *** ***** ",
        "***b*** **** ",
        "*a ** b ** ",
        "*a *** b ",
        "* ",
        "*a * ",
        "a**b *c** ",
        "[*a **b** ](u) ",
        "~~*a **b** ~~ ",
    ] {
        let repeated = piece.repeat(50_000);
        assert_parses_within_two_seconds(piece, &repeated);
        assert_parses_within_two_seconds(piece, &format!("***a** {repeated} *c"));
    }
}

#[test]
fn a_hundred_thousand_italics_with_an_unclosed_bold_parse_in_linear_time() {
    assert_parses_within_two_seconds("*a **b ", &"*a **b ".repeat(100_000));
}

#[test]
fn long_runs_and_deep_nesting_of_stars_parse_in_linear_time() {
    assert_parses_within_two_seconds("stars", &"*".repeat(200_000));
    assert_parses_within_two_seconds("stars then text", &format!("{}a", "*".repeat(200_000)));
    assert_parses_within_two_seconds("italic then stars", &format!("*a{}", "*".repeat(200_000)));
    for (open, close) in [
        ("*a **b ", " c** d*"),
        ("**a *b ", " c* d**"),
        ("***a ", " b***"),
    ] {
        let nested = format!("{}x{}", open.repeat(50_000), close.repeat(50_000));
        assert_parses_within_two_seconds(open, &nested);
    }
}
