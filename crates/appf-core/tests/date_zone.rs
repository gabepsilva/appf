use appf_core::delta::DeltaOp;
use appf_core::markdown::parse_rich_text;
use appf_core::mention::{date_value, date_value_in};
use appf_core::mention_lookup::keep_reminder_ids;
use jiff::tz::{Offset, TimeZone};
use serde_json::{json, Map, Value};

fn toronto() -> TimeZone {
    TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").expect("a POSIX zone")
}

fn stored(input: &str, zone: &TimeZone) -> String {
    date_value_in(input, zone).expect("a date").0
}

fn mention(op: &DeltaOp) -> &Value {
    &op.attributes.as_ref().expect("attributes")["mention"]
}

fn date_op(mention: Value) -> DeltaOp {
    let mut attributes = Map::new();
    attributes.insert("mention".to_string(), mention);
    DeltaOp::with_attributes("@", attributes)
}

#[test]
fn a_time_without_a_zone_is_stored_with_the_offset_of_the_local_zone_on_that_day() {
    assert_eq!(
        stored("2026-12-15T08:00", &toronto()),
        "2026-12-15T08:00:00.000-05:00"
    );
    assert_eq!(
        stored("2026-07-01 08:00:30", &toronto()),
        "2026-07-01T08:00:30.000-04:00"
    );
    let tokyo = TimeZone::fixed(Offset::constant(9));
    assert_eq!(
        stored("2026-12-15T08:00", &tokyo),
        "2026-12-15T08:00:00.000+09:00"
    );
    assert_eq!(
        stored("2026-12-15T08:00", &TimeZone::UTC),
        "2026-12-15T08:00:00.000+00:00"
    );
}

#[test]
fn a_time_with_a_zone_or_z_keeps_it() {
    for (input, want) in [
        ("2026-12-15T13:03Z", "2026-12-15T13:03:00.000Z"),
        ("2026-12-15T08:02-05:00", "2026-12-15T08:02:00.000-05:00"),
        (
            "2026-12-15T08:02:00.250+01:00",
            "2026-12-15T08:02:00.250+01:00",
        ),
    ] {
        assert_eq!(stored(input, &toronto()), want, "{input}");
    }
}

#[test]
fn a_day_without_a_time_stays_a_day_in_every_zone() {
    assert_eq!(
        date_value_in("2026-12-15", &toronto()).unwrap(),
        ("2026-12-15T00:00:00.000".to_string(), false)
    );
}

#[test]
fn a_day_that_does_not_exist_is_no_date_for_a_mention() {
    for input in ["2025-02-30", "2025-04-31T10:00", "2025-02-29T10:00+02:00"] {
        let error = date_value_in(input, &toronto()).unwrap_err();
        assert!(error.contains("is not a date"), "{input}: {error}");
    }
    assert!(date_value_in("2024-02-29", &toronto()).is_ok());
}

#[test]
fn a_date_mention_with_a_time_is_stored_with_the_offset_of_this_computer() {
    let parsed = parse_rich_text("@[x](date:2026-12-24T09:30)");
    let want = date_value("2026-12-24T09:30").unwrap().0;
    assert_eq!(want, stored("2026-12-24T09:30", &TimeZone::system()));
    assert_eq!(mention(&parsed[0])["date"], json!(want));
    assert!(want.len() > "2026-12-24T09:30:00.000".len(), "{want}");
}

#[test]
fn a_date_whose_reminder_becomes_none_keeps_its_reminder_id_as_in_the_web_app() {
    let old = vec![date_op(json!({
        "type": "date", "date": "2026-12-24T10:00:00.000", "include_time": true,
        "reminder_id": "r-1", "reminder_option": "oneHourBefore"
    }))];
    for text in [
        "@[x](date:2026-12-24T10:00?reminder=none)",
        "@[x](date:2026-12-24T10:00)",
    ] {
        let mut new = parse_rich_text(text);
        keep_reminder_ids(&old, &mut new);
        let found = mention(&new[0]);
        assert_eq!(found["reminder_id"], "r-1", "{text}: {found}");
        assert_eq!(found["reminder_option"], "none", "{text}: {found}");
    }
}

#[test]
fn a_date_that_keeps_a_reminder_keeps_its_reminder_id_also_when_it_was_stored_without_a_zone() {
    let old = vec![date_op(json!({
        "type": "date", "date": "2026-12-24T10:00:00.000", "include_time": true,
        "reminder_id": "r-1", "reminder_option": "oneHourBefore"
    }))];
    let mut new = parse_rich_text("@[x](date:2026-12-24T10:00?reminder=atTimeOfEvent)");
    keep_reminder_ids(&old, &mut new);
    let found = mention(&new[0]);
    assert_eq!(found["reminder_id"], "r-1");
    assert_eq!(found["reminder_option"], "atTimeOfEvent");
}

#[test]
fn a_date_that_never_had_a_reminder_gets_no_reminder_keys() {
    let old = vec![date_op(json!({
        "type": "date", "date": "2026-12-24T10:00:00.000", "include_time": true
    }))];
    let mut new = parse_rich_text("@[x](date:2026-12-24T10:00?reminder=none)");
    keep_reminder_ids(&old, &mut new);
    let found = mention(&new[0]);
    assert_eq!(found.get("reminder_id"), None);
    assert_eq!(found.get("reminder_option"), None);
}

#[test]
fn a_time_skipped_when_the_clocks_go_forward_is_stored_as_the_moment_it_names() {
    assert_eq!(
        stored("2026-03-08T02:30", &toronto()),
        "2026-03-08T03:30:00.000-04:00"
    );
    assert_eq!(
        stored("2026-03-08T02:30:15.250", &toronto()),
        "2026-03-08T03:30:15.250-04:00"
    );
    assert_eq!(
        stored("2026-03-08T01:59", &toronto()),
        "2026-03-08T01:59:00.000-05:00"
    );
}
