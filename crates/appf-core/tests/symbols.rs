use appf_core::delta::DeltaOp;
use appf_core::markdown::parse_markdown_to_blocks;
use appf_core::symbols::{blocks_with_typed_symbols, ops_with_typed_symbols, typed_symbols};
use serde_json::{json, Map, Value};

#[test]
fn arrows_and_a_long_dash_come_out_as_the_web_app_types_them() {
    assert_eq!(typed_symbols("a -> b => c -- d"), "a → b ⇒ c — d");
    assert_eq!(typed_symbols("a->b=>c--d"), "a→b⇒c—d");
}

#[test]
fn each_sequence_is_read_from_left_to_right_as_keys_are_typed() {
    assert_eq!(typed_symbols("---"), "—-");
    assert_eq!(typed_symbols("----"), "——");
    assert_eq!(typed_symbols("-->"), "—>");
    assert_eq!(typed_symbols("<->"), "<→");
    assert_eq!(typed_symbols("<=>"), "<⇒");
    assert_eq!(typed_symbols("==>"), "=⇒");
    assert_eq!(typed_symbols("<- <= >= - > = >"), "<- <= >= - > = >");
}

#[test]
fn an_address_stays_as_written() {
    for text in [
        "https://example.com/a--b->c",
        "see http://example.com/x=>y now",
        "www.example.com/a--b",
        "mailto:user--x@example.com",
    ] {
        assert_eq!(typed_symbols(text), text);
    }
    assert_eq!(
        typed_symbols("a -> https://example.com/a--b -> c"),
        "a → https://example.com/a--b → c"
    );
}

fn attrs(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

#[test]
fn code_formulas_and_mentions_in_text_stay_as_written() {
    let mut ops = vec![
        DeltaOp::plain("a -> "),
        DeltaOp::with_attributes("x -> y", attrs(json!({"code": true}))),
        DeltaOp::with_attributes("$", attrs(json!({"formula": "x -> y"}))),
        DeltaOp::with_attributes("$", attrs(json!({"mention": {"type": "date"}}))),
        DeltaOp::with_attributes("b -- c", attrs(json!({"bold": true}))),
        DeltaOp::with_attributes(
            "link -> text",
            attrs(json!({"href": "https://example.com/a--b"})),
        ),
    ];
    ops_with_typed_symbols(&mut ops);
    let inserts: Vec<&str> = ops.iter().map(|op| op.insert.as_str()).collect();
    assert_eq!(
        inserts,
        ["a → ", "x -> y", "$", "$", "b — c", "link → text"]
    );
    assert_eq!(
        ops[5].attributes.as_ref().unwrap()["href"],
        "https://example.com/a--b"
    );
}

#[test]
fn a_dash_and_a_bracket_in_two_pieces_of_text_are_not_joined() {
    let mut ops = vec![
        DeltaOp::with_attributes("a -", attrs(json!({"bold": true}))),
        DeltaOp::plain("> b"),
    ];
    ops_with_typed_symbols(&mut ops);
    assert_eq!(ops[0].insert, "a -");
    assert_eq!(ops[1].insert, "> b");
}

#[test]
fn markdown_keeps_code_blocks_inline_code_links_and_formulas_as_written() {
    let markdown = "# a -> b\n\n- c => d\n\n```\nx -> y -- z\n```\n\n\
                    e `f -> g` h -- i\n\n[j -> k](https://example.com/l--m)\n\n$$\nn -> o\n$$\n\n\
                    | p -> q |\n| --- |\n| r -- s |\n";
    let mut blocks = parse_markdown_to_blocks(markdown, None);
    blocks_with_typed_symbols(&mut blocks);
    let blocks = serde_json::to_value(&blocks).unwrap();
    assert_eq!(blocks[0]["data"]["delta"][0]["insert"], "a → b");
    assert_eq!(blocks[1]["data"]["delta"][0]["insert"], "c ⇒ d");
    assert_eq!(blocks[2]["data"]["delta"][0]["insert"], "x -> y -- z");
    assert_eq!(
        blocks[3]["data"]["delta"],
        json!([
            {"insert": "e "},
            {"insert": "f -> g", "attributes": {"code": true}},
            {"insert": " h — i"}
        ])
    );
    assert_eq!(
        blocks[4]["data"]["delta"],
        json!([{"insert": "j → k", "attributes": {"href": "https://example.com/l--m"}}])
    );
    assert_eq!(blocks[5]["data"]["formula"], "n -> o");
    let cell = |row: usize| &blocks[6]["children"][row]["children"][0]["children"][0];
    assert_eq!(cell(0)["data"]["delta"][0]["insert"], "p → q");
    assert_eq!(cell(1)["data"]["delta"][0]["insert"], "r — s");
}
