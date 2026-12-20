use appf_core::delta::DeltaOp;
use appf_core::markdown::{parse_content_to_blocks, parse_rich_text, parse_rich_text_checked};
use appf_core::mention::mention_of_target;
use appf_core::render::delta_to_markdown;
use serde_json::{json, Value};

const PAGE: &str = "0b1c2d3e-4f50-4a61-8b72-9c8d7e6f5a4b";
const PERSON: &str = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";

fn ops(value: Value) -> Vec<DeltaOp> {
    serde_json::from_value(value).unwrap()
}

fn mention(op: &DeltaOp) -> &Value {
    op.attributes
        .as_ref()
        .and_then(|attributes| attributes.get("mention"))
        .unwrap_or(&Value::Null)
}

fn round_trip(delta: Value) {
    let delta = ops(delta);
    let markdown = delta_to_markdown(&delta);
    assert_eq!(parse_rich_text(&markdown), delta, "{markdown}");
}

#[test]
fn a_page_mention_stands_inside_a_sentence() {
    let parsed = parse_rich_text(&format!("See @[Plan]({PAGE}) for the details."));
    assert_eq!(parsed.len(), 3, "{parsed:?}");
    assert_eq!(parsed[0], DeltaOp::plain("See "));
    assert_eq!(parsed[1].insert, "@");
    assert_eq!(
        mention(&parsed[1]),
        &json!({"type": "page", "page_id": PAGE})
    );
    assert_eq!(parsed[2], DeltaOp::plain(" for the details."));
}

#[test]
fn a_page_mention_can_point_at_a_block_of_the_page() {
    let parsed = parse_rich_text(&format!("@[Plan]({PAGE}#b-9)"));
    assert_eq!(
        mention(&parsed[0]),
        &json!({"type": "page", "page_id": PAGE, "block_id": "b-9"})
    );
}

#[test]
fn a_web_address_after_the_at_sign_is_a_link_mention() {
    let parsed = parse_rich_text("Read @[Example](https://example.com/a) first.");
    assert_eq!(
        mention(&parsed[1]),
        &json!({"type": "externalLink", "url": "https://example.com/a"})
    );
    assert_eq!(parsed[2], DeltaOp::plain(" first."));
}

#[test]
fn a_person_mention_keeps_who_to_look_up() {
    let parsed = parse_rich_text("Ask @[Ada](person:user@example.com) now.");
    assert_eq!(
        mention(&parsed[1]),
        &json!({"type": "person", "person_id": "user@example.com", "person_name": "Ada"})
    );
}

#[test]
fn a_date_mention_is_a_day_or_a_day_with_a_time() {
    let parsed = parse_rich_text("Due @[24 Dec](date:2026-12-24) or @[x](date:2026-12-24T09:30).");
    assert_eq!(
        mention(&parsed[1]),
        &json!({"type": "date", "date": "2026-12-24T00:00:00.000", "include_time": false})
    );
    assert_eq!(
        mention(&parsed[3]),
        &json!({"type": "date", "date": appf_core::mention::date_value("2026-12-24T09:30").unwrap().0, "include_time": true})
    );
}

#[test]
fn a_date_mention_keeps_the_offset_and_an_end() {
    let parsed = parse_rich_text("@[x](date:2026-12-16T09:00:00-05:00/2026-12-17T10:00:00-05:00)");
    assert_eq!(
        mention(&parsed[0]),
        &json!({
            "type": "date",
            "date": "2026-12-16T09:00:00.000-05:00",
            "end": "2026-12-17T10:00:00.000-05:00",
            "include_time": true
        })
    );
}

#[test]
fn a_reminder_is_a_date_mention_with_a_reminder_id_and_option() {
    let parsed = parse_rich_text("@[x](date:2026-12-24T09:00?reminder=oneHourBefore)");
    let found = mention(&parsed[0]);
    assert_eq!(found["type"], "date");
    assert_eq!(found["reminder_option"], "oneHourBefore");
    let id = found["reminder_id"].as_str().unwrap();
    assert_eq!(uuid::Uuid::parse_str(id).unwrap().to_string(), id);
}

#[test]
fn a_bad_date_or_reminder_is_refused_with_the_reason() {
    for text in [
        "@[x](date:2026-13-01)",
        "@[x](date:tomorrow)",
        "@[x](date:2026-12-24?reminder=soon)",
        "@[x](person:)",
    ] {
        let refused = parse_rich_text_checked(text).unwrap_err();
        assert!(!refused.is_empty(), "{text}");
    }
    assert!(parse_content_to_blocks("Due @[x](date:2026-02-31x)", "markdown").is_err());
}

#[test]
fn a_reminder_that_needs_a_time_is_refused_on_a_date_without_one_as_in_doc_add_date() {
    let refused =
        parse_rich_text_checked("@[x](date:2027-02-01?reminder=oneHourBefore)").unwrap_err();
    assert!(refused.contains("needs a time"), "{refused}");
    for text in [
        "@[x](date:2027-02-01?reminder=oneDayBefore)",
        "@[x](date:2027-02-01?reminder=none)",
        "@[x](date:2027-02-01T09:00?reminder=oneHourBefore)",
    ] {
        assert!(parse_rich_text_checked(text).is_ok(), "{text}");
    }
}

#[test]
fn an_inline_formula_stands_between_dollar_signs() {
    let parsed = parse_rich_text("Area $a^2$ here.");
    assert_eq!(parsed.len(), 3, "{parsed:?}");
    assert_eq!(parsed[1].insert, "$");
    assert_eq!(
        parsed[1].attributes.as_ref().unwrap().get("formula"),
        Some(&json!("a^2"))
    );
}

#[test]
fn dollar_amounts_stay_text() {
    for text in [
        "It costs $5 and $10.",
        "$ 5 $",
        "a $b $c",
        "Pay $5",
        "1$ and 2$",
    ] {
        assert_eq!(parse_rich_text(text), vec![DeltaOp::plain(text)], "{text}");
    }
}

#[test]
fn an_escaped_at_sign_or_dollar_stays_text() {
    assert_eq!(
        parse_rich_text("\\@[x](https://example.com) \\$a$"),
        vec![
            DeltaOp::plain("@"),
            DeltaOp::with_attributes(
                "x",
                serde_json::Map::from_iter([("href".to_string(), json!("https://example.com"))])
            ),
            DeltaOp::plain(" $a$"),
        ]
    );
}

#[test]
fn mentions_and_formulas_print_in_the_form_that_writes_them() {
    let delta = ops(json!([
        { "insert": "See " },
        { "insert": "@", "attributes": { "mention": { "type": "page", "page_id": PAGE } } },
        { "insert": ", on " },
        { "insert": "@", "attributes": { "mention": { "type": "date", "date": "2026-12-16T00:00:00-05:00", "include_time": false } } },
        { "insert": " at " },
        { "insert": "@", "attributes": { "mention": { "type": "date", "date": "2026-12-16T09:00:00-05:00", "include_time": true, "reminder_id": "r-1", "reminder_option": "atTimeOfEvent" } } },
        { "insert": ", ask " },
        { "insert": "@", "attributes": { "mention": { "type": "person", "person_id": PERSON, "person_name": "Ada" } } },
        { "insert": ", read " },
        { "insert": "@", "attributes": { "mention": { "type": "externalLink", "url": "https://example.com" } } },
        { "insert": ", area " },
        { "insert": "$", "attributes": { "formula": "a^2" } }
    ]));
    assert_eq!(
        delta_to_markdown(&delta),
        format!(
            "See @[Page]({PAGE}), on @[2026-12-16](date:2026-12-16) at @[2026-12-16 09:00](date:2026-12-16T09:00:00-05:00?reminder=atTimeOfEvent), ask @[Ada](person:{PERSON}), read @[https://example.com](https://example.com), area $a^2$"
        )
    );
}

#[test]
fn mentions_formulas_and_dollars_come_back_from_what_doc_get_prints() {
    round_trip(json!([
        { "insert": "See " },
        { "insert": "@", "attributes": { "mention": { "type": "page", "page_id": PAGE } } },
        { "insert": " and " },
        { "insert": "@", "attributes": { "mention": { "type": "page", "page_id": PAGE, "block_id": "b-1" } } },
        { "insert": " for " },
        { "insert": "@", "attributes": { "mention": { "type": "externalLink", "url": "https://example.com/a" } } },
        { "insert": ", due " },
        { "insert": "@", "attributes": { "mention": { "type": "date", "date": "2026-12-24T00:00:00.000", "include_time": false } } },
        { "insert": ", area " },
        { "insert": "$", "attributes": { "formula": "a^2" } },
        { "insert": " costs $5 and $10, mail@" }
    ]));
    round_trip(json!([
        { "insert": "x@" },
        { "insert": "link", "attributes": { "href": "https://example.com" } },
        { "insert": " $a$ b" }
    ]));
}

#[test]
fn mention_kinds_that_cannot_be_written_keep_their_old_form() {
    let delta = ops(json!([
        { "insert": "@", "attributes": { "mention": { "type": "childPage" } } },
        { "insert": " " },
        { "insert": "@", "attributes": { "mention": { "type": "page", "page_id": "v-1", "block_id": "r-1", "database_id": "d-1", "data": { "title": "Row one" } } } }
    ]));
    assert_eq!(delta_to_markdown(&delta), "Sub-page [Row one](v-1#r-1)");
}

#[test]
fn a_sub_page_mention_comes_back_as_one() {
    round_trip(json!([
        { "insert": "Create an automated " },
        { "insert": "@", "attributes": { "mention": { "type": "childPage", "page_id": PAGE } } },
        { "insert": "that triggers " },
        { "insert": "@", "attributes": { "mention": { "type": "page", "page_id": PAGE } } }
    ]));
}

#[test]
fn a_sub_page_mention_names_a_whole_page() {
    for (target, reason) in [
        ("subpage:", "needs the id or path"),
        ("subpage:p#b", "whole page"),
    ] {
        let refusal = mention_of_target(target, "x").unwrap_err();
        assert!(refusal.contains(reason), "{refusal}");
    }
}
