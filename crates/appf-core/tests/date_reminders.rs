use appf_core::collab_edit::{
    date_cell, encode_cell, link_reminders, mutate_row_cells, CellField, DateCell, StagedCell,
    FIELD_TYPE_DATE_TIME,
};
use appf_core::reminders::{
    add_reminder, all_reminders, check_reminder, find_reminder, new_reminder_id, notification_time,
    option_of, remove_reminder, reschedule_reminder, rescheduled_time, user_awareness_id, Event,
    NewReminder, TimeZone,
};
use serde_json::{json, Value};
use yrs::updates::decoder::Decode;
use yrs::{Doc, In, Map, MapPrelim, ReadTxn, Transact, Update};

const EVENT: i64 = 1_804_672_800;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const MIDNIGHT_UTC: i64 = EVENT - 10 * HOUR;
const DAY_ALONE_EVENT: i64 = MIDNIGHT_UTC + 12 * HOUR;
const VIEW: &str = "c0000003-0000-4000-8000-000000000003";
const ROW: &str = "d0000004-0000-4000-8000-000000000004";

fn timed(seconds: i64) -> Event {
    Event {
        seconds,
        include_time: true,
    }
}

fn day_alone(seconds: i64) -> Event {
    Event {
        seconds,
        include_time: false,
    }
}

fn utc() -> TimeZone {
    TimeZone::UTC
}

fn five_hours_behind() -> TimeZone {
    TimeZone::fixed(jiff::tz::offset(-5))
}

fn timed_options() -> [(&'static str, i64); 7] {
    [
        ("atTimeOfEvent", 0),
        ("fiveMinsBefore", 5 * 60),
        ("tenMinsBefore", 10 * 60),
        ("fifteenMinsBefore", 15 * 60),
        ("thirtyMinsBefore", 30 * 60),
        ("oneHourBefore", HOUR),
        ("twoHoursBefore", 2 * HOUR),
    ]
}

#[test]
fn the_event_is_ten_in_the_morning_utc_on_the_tenth_of_march_2027() {
    assert_eq!(
        jiff::Timestamp::from_second(EVENT).unwrap().to_string(),
        "2027-03-10T10:00:00Z"
    );
}

#[test]
fn a_timed_reminder_fires_that_long_before_the_event() {
    for (option, before) in timed_options() {
        assert_eq!(
            notification_time(option, timed(EVENT), &utc()),
            Some(EVENT - before),
            "{option}"
        );
    }
}

#[test]
fn a_day_reminder_fires_at_nine_on_the_day_or_that_many_days_before_in_local_time() {
    for (option, day) in [
        ("onDayOfEvent", 0),
        ("oneDayBefore", -1),
        ("twoDaysBefore", -2),
        ("oneWeekBefore", -7),
    ] {
        let nine = MIDNIGHT_UTC + day * DAY + 9 * HOUR;
        assert_eq!(
            notification_time(option, timed(EVENT), &utc()),
            Some(nine),
            "{option}"
        );
        assert_eq!(
            notification_time(option, timed(EVENT), &five_hours_behind()),
            Some(nine + 5 * HOUR),
            "{option}"
        );
    }
}

#[test]
fn a_date_without_a_time_gets_its_day_reminder_on_the_same_local_day() {
    assert_eq!(
        notification_time(
            "onDayOfEvent",
            day_alone(DAY_ALONE_EVENT),
            &five_hours_behind()
        ),
        Some(MIDNIGHT_UTC + 14 * HOUR)
    );
    assert_eq!(
        notification_time("oneDayBefore", day_alone(DAY_ALONE_EVENT), &utc()),
        Some(MIDNIGHT_UTC - DAY + 9 * HOUR)
    );
}

fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).expect("a time zone")
}

#[test]
fn a_date_without_a_time_gets_its_day_reminder_on_that_date_east_and_west_of_utc() {
    let auckland = zone("Pacific/Auckland");
    let pago_pago = zone("Pacific/Pago_Pago");
    let date = day_alone(DAY_ALONE_EVENT);
    assert_eq!(
        notification_time("onDayOfEvent", date, &auckland),
        Some(MIDNIGHT_UTC - 13 * HOUR + 9 * HOUR)
    );
    assert_eq!(
        notification_time("oneDayBefore", date, &auckland),
        Some(MIDNIGHT_UTC - 13 * HOUR - 15 * HOUR)
    );
    assert_eq!(
        notification_time("onDayOfEvent", date, &pago_pago),
        Some(MIDNIGHT_UTC + 11 * HOUR + 9 * HOUR)
    );
    for zone in [auckland, pago_pago] {
        for option in [
            "onDayOfEvent",
            "oneDayBefore",
            "twoDaysBefore",
            "oneWeekBefore",
        ] {
            let at = notification_time(option, date, &zone).unwrap();
            assert_eq!(option_of(date, at, &zone), Some(option), "{option}");
        }
    }
}

#[test]
fn a_reminder_added_where_the_list_is_missing_arrives_with_the_list_it_goes_into() {
    for parent in ["user_awareness", "something_else"] {
        let server = Doc::new();
        {
            let root = server.get_or_insert_map("data");
            let mut txn = server.transact_mut();
            root.insert(&mut txn, parent, MapPrelim::default());
        }
        let state = server
            .transact()
            .encode_state_as_update_v1(&yrs::StateVector::default());
        let fetched = || {
            let doc = Doc::new();
            doc.transact_mut()
                .apply_update(Update::decode_v1(&state).expect("an update"))
                .expect("applied");
            doc
        };
        let local = fetched();
        assert_eq!(find_reminder(&local, "r1"), None);
        let since = local.transact().state_vector();
        add_reminder(&local, &reminder("r1", EVENT, EVENT - DAY));
        let pushed = local.transact().encode_state_as_update_v1(&since);
        let on_the_server = fetched();
        on_the_server
            .transact_mut()
            .apply_update(Update::decode_v1(&pushed).expect("an update"))
            .expect("applied");
        assert_eq!(
            find_reminder(&on_the_server, "r1").map(|found| found["id"].clone()),
            Some(json!("r1")),
            "{parent}"
        );
    }
}

#[test]
fn none_and_unknown_names_have_no_time() {
    assert_eq!(notification_time("none", timed(EVENT), &utc()), None);
    assert_eq!(notification_time("custom", timed(EVENT), &utc()), None);
}

#[test]
fn the_option_is_read_back_from_the_event_and_the_time_as_the_desktop_app_does() {
    for option in [
        "atTimeOfEvent",
        "fiveMinsBefore",
        "tenMinsBefore",
        "fifteenMinsBefore",
        "thirtyMinsBefore",
        "oneHourBefore",
        "twoHoursBefore",
        "onDayOfEvent",
        "oneDayBefore",
        "twoDaysBefore",
        "oneWeekBefore",
    ] {
        let zone = five_hours_behind();
        let at = notification_time(option, timed(EVENT), &zone).unwrap();
        assert_eq!(option_of(timed(EVENT), at, &zone), Some(option), "{option}");
    }
    assert_eq!(option_of(timed(EVENT), EVENT - 7 * 60, &utc()), None);
}

#[test]
fn a_new_date_keeps_the_option_or_else_the_distance() {
    let later = EVENT + 2 * DAY;
    let day_before = notification_time("oneDayBefore", timed(EVENT), &utc()).unwrap();
    assert_eq!(
        rescheduled_time(timed(EVENT), day_before, timed(later), &utc()),
        day_before + 2 * DAY
    );
    assert_eq!(
        rescheduled_time(timed(EVENT), EVENT - 7 * 60, timed(later), &utc()),
        later - 7 * 60
    );
}

#[test]
fn a_timed_reminder_needs_a_date_with_a_time_and_a_day_reminder_does_not() {
    for (option, _) in timed_options() {
        let refused = check_reminder(option, false).unwrap_err();
        assert!(refused.contains("needs a time"), "{refused}");
        assert_eq!(check_reminder(option, true), Ok(option));
    }
    for option in [
        "onDayOfEvent",
        "oneDayBefore",
        "twoDaysBefore",
        "oneWeekBefore",
        "none",
    ] {
        assert_eq!(check_reminder(option, false), Ok(option));
    }
    assert!(check_reminder("soon", true)
        .unwrap_err()
        .contains("not a reminder"));
}

#[test]
fn the_reminders_of_a_user_live_in_the_collab_named_after_the_user_and_the_workspace() {
    assert_eq!(
        user_awareness_id(
            "a0000001-0000-4000-8000-000000000001",
            "b0000002-0000-4000-8000-000000000002"
        )
        .unwrap(),
        "02a5db93-dea4-537a-bc63-f7004de80673"
    );
    assert!(user_awareness_id("not-a-uuid", "w").is_err());
}

#[test]
fn a_new_reminder_id_is_a_nanoid_of_twenty_one_url_safe_characters() {
    let first = new_reminder_id();
    assert_eq!(first.len(), 21);
    assert!(first
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
    assert_ne!(first, new_reminder_id());
}

fn reminder(id: &str, scheduled_at: i64, now: i64) -> NewReminder<'_> {
    NewReminder {
        id,
        view_id: VIEW,
        row_id: ROW,
        scheduled_at,
        include_time: true,
        now,
    }
}

fn server_made_reminders() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    root.insert(
        &mut txn,
        "user_awareness",
        MapPrelim::from_iter([
            ("appearance_settings", In::Map(MapPrelim::default())),
            ("reminders", In::Array(yrs::ArrayPrelim::default())),
        ]),
    );
    drop(txn);
    doc
}

#[test]
fn a_reminder_record_has_the_shape_the_desktop_app_writes() {
    let doc = server_made_reminders();
    add_reminder(&doc, &reminder("r1", EVENT - HOUR, EVENT - DAY));
    assert_eq!(
        all_reminders(&doc),
        vec![json!({
            "id": "r1",
            "object_id": VIEW,
            "scheduled_at": EVENT - HOUR,
            "is_ack": false,
            "is_read": false,
            "ty": 1,
            "title": "Reminder",
            "message": "Remember to check this before you forget!",
            "meta": {
                "include_time": "true",
                "row_id": ROW,
                "created_at": ((EVENT - DAY) * 1000).to_string(),
            },
        })]
    );
}

#[test]
fn a_reminder_whose_time_has_passed_is_written_as_acknowledged() {
    let doc = server_made_reminders();
    add_reminder(&doc, &reminder("r1", EVENT - HOUR, EVENT));
    assert_eq!(find_reminder(&doc, "r1").unwrap()["is_ack"], json!(true));
}

#[test]
fn a_reminder_goes_into_the_list_the_server_made_and_into_a_new_one_when_there_is_none() {
    let doc = server_made_reminders();
    add_reminder(&doc, &reminder("r1", EVENT, EVENT - DAY));
    add_reminder(&doc, &reminder("r2", EVENT, EVENT - DAY));
    let ids: Vec<Value> = all_reminders(&doc)
        .iter()
        .map(|r| r["id"].clone())
        .collect();
    assert_eq!(ids, [json!("r1"), json!("r2")]);
    let empty = Doc::new();
    add_reminder(&empty, &reminder("r3", EVENT, EVENT - DAY));
    assert_eq!(find_reminder(&empty, "r3").unwrap()["id"], json!("r3"));
}

#[test]
fn removing_a_reminder_takes_out_only_that_one() {
    let doc = server_made_reminders();
    add_reminder(&doc, &reminder("r1", EVENT, EVENT - DAY));
    add_reminder(&doc, &reminder("r2", EVENT, EVENT - DAY));
    assert!(remove_reminder(&doc, "r1"));
    assert!(!remove_reminder(&doc, "r1"));
    assert_eq!(find_reminder(&doc, "r1"), None);
    assert!(find_reminder(&doc, "r2").is_some());
}

#[test]
fn rescheduling_changes_the_time_the_acknowledgement_and_include_time_and_keeps_the_rest_of_meta() {
    let doc = server_made_reminders();
    add_reminder(&doc, &reminder("r1", EVENT, EVENT - DAY));
    assert!(reschedule_reminder(
        &doc,
        "r1",
        EVENT - 2 * DAY,
        false,
        EVENT - DAY
    ));
    let found = find_reminder(&doc, "r1").unwrap();
    assert_eq!(found["scheduled_at"], json!(EVENT - 2 * DAY));
    assert_eq!(found["is_ack"], json!(true));
    assert_eq!(found["meta"]["include_time"], json!("false"));
    assert_eq!(found["meta"]["row_id"], json!(ROW));
    assert_eq!(
        found["meta"]["created_at"],
        json!(((EVENT - DAY) * 1000).to_string())
    );
    assert!(!reschedule_reminder(&doc, "missing", EVENT, true, EVENT));
}

fn due() -> CellField {
    CellField {
        id: "D".into(),
        name: "Due".into(),
        field_type: FIELD_TYPE_DATE_TIME,
        content: json!({}),
    }
}

fn row_with_a_date(reminder_id: &str) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let cell = MapPrelim::from_iter([
        ("data", In::from(EVENT.to_string())),
        ("include_time", In::from(true)),
        ("field_type", In::from(FIELD_TYPE_DATE_TIME)),
        ("reminder_id", In::from(reminder_id)),
    ]);
    root.insert(
        &mut txn,
        "data",
        MapPrelim::from_iter([
            ("id", In::from(ROW)),
            ("database_id", In::from("DB")),
            ("last_modified", In::from(1_i64)),
            (
                "cells",
                In::Map(MapPrelim::from_iter([("D", In::Map(cell))])),
            ),
        ]),
    );
    drop(txn);
    doc
}

#[test]
fn a_date_cell_is_read_with_its_time_and_its_reminder_id() {
    assert_eq!(
        date_cell(&row_with_a_date("r1"), "D"),
        DateCell {
            seconds: Some(EVENT),
            include_time: true,
            reminder_id: "r1".into(),
        }
    );
    assert_eq!(date_cell(&row_with_a_date(""), "X"), DateCell::default());
}

#[test]
fn a_new_date_keeps_the_reminder_id_of_the_cell() {
    let before = date_cell(&row_with_a_date("r1"), "D");
    let entries = encode_cell(&due(), &json!("2027-03-12"), None).unwrap();
    let after = before.after(&entries);
    assert_eq!(after.reminder_id, "r1");
    assert!(!after.include_time);
    assert_eq!(after.seconds, Some(MIDNIGHT_UTC + 2 * DAY + 12 * HOUR));
    let cleared = before.after(&encode_cell(&due(), &json!(""), None).unwrap());
    assert_eq!(cleared.seconds, None);
}

#[test]
fn linking_a_reminder_writes_its_id_into_the_date_cell_and_keeps_the_date() {
    let doc = row_with_a_date("");
    link_reminders(&doc, ROW, &[("D".into(), "r9".into())]).unwrap();
    assert_eq!(date_cell(&doc, "D").reminder_id, "r9");
    assert_eq!(date_cell(&doc, "D").seconds, Some(EVENT));
    link_reminders(&doc, ROW, &[("D".into(), String::new())]).unwrap();
    assert_eq!(date_cell(&doc, "D").reminder_id, "");
}

#[test]
fn a_reminder_cannot_be_linked_to_a_cell_the_row_does_not_have() {
    let doc = row_with_a_date("");
    let refused = link_reminders(&doc, ROW, &[("X".into(), "r9".into())]).unwrap_err();
    assert!(refused.to_string().contains("no cell X"), "{refused}");
}

#[test]
fn a_date_written_in_the_same_change_as_its_reminder_id_gets_both() {
    let doc = row_with_a_date("");
    let entries = encode_cell(&due(), &json!("2027-03-12T10:00:00Z"), None).unwrap();
    mutate_row_cells(
        &doc,
        "DB",
        &[StagedCell {
            field: due(),
            entries,
        }],
        ROW,
    )
    .unwrap();
    link_reminders(&doc, ROW, &[("D".into(), "r9".into())]).unwrap();
    let cell = date_cell(&doc, "D");
    assert_eq!(
        (cell.seconds, cell.reminder_id.as_str()),
        (Some(EVENT + 2 * DAY), "r9")
    );
}
