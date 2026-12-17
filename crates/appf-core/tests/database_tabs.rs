use appf_core::collab_fields::{database_views, DatabaseView};
use appf_core::collab_views::{
    board_group_ids, board_groups, clear_view_grouping, group_board_by, group_view_by,
    number_group_label, remove_view, rename_view, set_board_flag, set_date_field, set_date_groups,
    set_group_visible, set_view_group_visible, set_view_hide_empty, view_group_ids, BoardGroup,
    END_FIELD, HIDE_EMPTY_GROUPS, START_FIELD,
};
use serde_json::{json, Value};
use yrs::{Any, Doc, In, Map, MapPrelim, Transact};

const DB: &str = "a0000002-0000-4000-8000-000000000002";

fn database() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        database.insert(&mut txn, "id", DB);
        let fields = database.insert(&mut txn, "fields", MapPrelim::default());
        for (id, name, kind) in [
            ("F1", "Name", 0i64),
            ("F2", "Status", 3),
            ("F3", "Done", 5),
            ("F4", "Due", 2),
            ("F5", "Count", 1),
            ("F6", "Edited", 8),
        ] {
            let field = fields.insert(&mut txn, id, MapPrelim::default());
            field.insert(&mut txn, "id", id);
            field.insert(&mut txn, "name", name);
            field.insert(&mut txn, "is_primary", id == "F1");
            field.insert(&mut txn, "ty", In::from(Any::from(kind)));
        }
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        for (id, layout) in [("V1", 0i64), ("V2", 1), ("V3", 2), ("V4", 8)] {
            let view = views.insert(&mut txn, id, MapPrelim::default());
            view.insert(&mut txn, "id", id);
            view.insert(&mut txn, "name", id);
            view.insert(&mut txn, "layout", In::from(Any::from(layout)));
            view.insert(&mut txn, "modified_at", In::from(Any::from(1i64)));
        }
    }
    doc
}

fn view(doc: &Doc, id: &str) -> DatabaseView {
    let views = database_views(doc, DB).expect("views");
    views.into_iter().find(|view| view.id == id).expect(id)
}

fn groups(doc: &Doc, id: &str) -> Vec<(String, bool)> {
    let (_, groups) = board_groups(&view(doc, id).groups).expect("grouped");
    groups
        .into_iter()
        .map(|group| (group.id, group.visible))
        .collect()
}

fn board_setting(doc: &Doc, key: &str) -> Value {
    view(doc, "V2").layout_settings["1"][key].clone()
}

#[test]
fn a_view_gets_a_new_name_and_a_new_time() {
    let doc = database();
    rename_view(&doc, DB, "V1", "Open bugs").expect("renamed");
    assert_eq!(view(&doc, "V1").name, "Open bugs");
    assert!(rename_view(&doc, DB, "V9", "x").is_err());
}

#[test]
fn a_view_is_taken_out_of_the_database() {
    let doc = database();
    assert!(remove_view(&doc, DB, "V3").expect("removed"));
    assert!(!remove_view(&doc, DB, "V3").expect("gone already"));
    let ids: Vec<String> = database_views(&doc, DB)
        .expect("views")
        .into_iter()
        .map(|view| view.id)
        .collect();
    assert_eq!(ids, ["V1", "V2", "V4"]);
}

#[test]
fn a_board_grouped_by_a_select_has_a_group_without_a_value_and_one_per_option() {
    let doc = database();
    let options = ["o1".to_string(), "o2".to_string()];
    let id = group_board_by(&doc, DB, "V2", "F2", &options).expect("grouped");
    assert!(id.starts_with("g:") && id.len() == 8, "{id}");
    let stored = &view(&doc, "V2").groups[0];
    assert_eq!(stored["field_id"], "F2");
    assert_eq!(stored["ty"], 3);
    assert_eq!(stored["content"], "");
    assert_eq!(stored["collapsed_group_ids"], json!([]));
    assert_eq!(
        groups(&doc, "V2"),
        [("F2", true), ("o1", true), ("o2", true)].map(|(id, shown)| (id.to_string(), shown))
    );
}

#[test]
fn a_board_grouped_by_a_checkbox_has_a_checked_and_an_unchecked_group() {
    let doc = database();
    group_board_by(&doc, DB, "V2", "F2", &["o1".to_string()]).expect("first");
    group_board_by(&doc, DB, "V2", "F3", &[]).expect("again");
    assert_eq!(view(&doc, "V2").groups.len(), 1);
    assert_eq!(
        groups(&doc, "V2"),
        [("Yes".to_string(), true), ("No".to_string(), true)]
    );
    assert_eq!(
        board_group_ids("F3", 5, &["ignored".to_string()]),
        ["Yes", "No"]
    );
}

#[test]
fn only_a_board_is_grouped_and_only_by_a_select_or_a_checkbox() {
    let doc = database();
    assert!(group_board_by(&doc, DB, "V1", "F2", &[]).is_err());
    assert!(group_board_by(&doc, DB, "V2", "F5", &[]).is_err());
    assert!(group_board_by(&doc, DB, "V2", "F9", &[]).is_err());
}

#[test]
fn hiding_the_group_without_a_value_also_hides_the_column_of_cards_without_a_value() {
    let doc = database();
    group_board_by(&doc, DB, "V2", "F2", &["o1".to_string()]).expect("grouped");
    set_group_visible(&doc, DB, "V2", "o1", false).expect("hidden");
    assert_eq!(board_setting(&doc, "hide_ungrouped_column"), Value::Null);
    set_group_visible(&doc, DB, "V2", "F2", false).expect("hidden");
    assert_eq!(board_setting(&doc, "hide_ungrouped_column"), true);
    assert_eq!(
        groups(&doc, "V2"),
        [("F2".to_string(), false), ("o1".to_string(), false)]
    );
    set_group_visible(&doc, DB, "V2", "F2", true).expect("shown");
    assert_eq!(board_setting(&doc, "hide_ungrouped_column"), false);
    assert!(set_group_visible(&doc, DB, "V2", "o9", true).is_err());
}

#[test]
fn a_board_hides_its_empty_groups() {
    let doc = database();
    set_board_flag(&doc, DB, "V2", HIDE_EMPTY_GROUPS, true).expect("set");
    assert_eq!(board_setting(&doc, HIDE_EMPTY_GROUPS), true);
    assert!(set_board_flag(&doc, DB, "V3", HIDE_EMPTY_GROUPS, true).is_err());
}

#[test]
fn the_groups_of_a_board_are_read_with_the_one_without_a_value_marked() {
    let stored = json!([{"field_id": "F2", "groups": [
        {"id": "F2", "visible": false}, {"id": "o1"}]}]);
    let (field, groups) = board_groups(stored.as_array().expect("list")).expect("grouped");
    assert_eq!(field, "F2");
    assert_eq!(
        groups,
        [
            BoardGroup {
                id: "F2".into(),
                visible: false,
                no_status: true
            },
            BoardGroup {
                id: "o1".into(),
                visible: true,
                no_status: false
            },
        ]
    );
    assert!(board_groups(&[]).is_none());
}

#[test]
fn a_calendar_and_a_timeline_lay_rows_on_a_date_field() {
    let doc = database();
    set_date_field(&doc, DB, "V3", START_FIELD, Some("F4")).expect("calendar");
    assert_eq!(view(&doc, "V3").layout_settings["2"]["field_id"], "F4");
    set_date_field(&doc, DB, "V4", START_FIELD, Some("F6")).expect("start");
    set_date_field(&doc, DB, "V4", END_FIELD, Some("F4")).expect("end");
    let timeline = view(&doc, "V4").layout_settings["8"].clone();
    assert_eq!(
        (
            timeline["field_id"].clone(),
            timeline["end_field_id"].clone()
        ),
        (json!("F6"), json!("F4"))
    );
    set_date_field(&doc, DB, "V4", END_FIELD, None).expect("no end");
    assert_eq!(
        view(&doc, "V4").layout_settings["8"]["end_field_id"],
        Value::Null
    );
}

#[test]
fn a_date_field_is_refused_on_other_views_and_other_fields() {
    let doc = database();
    assert!(set_date_field(&doc, DB, "V3", START_FIELD, Some("F5")).is_err());
    assert!(set_date_field(&doc, DB, "V2", START_FIELD, Some("F4")).is_err());
    assert!(set_date_field(&doc, DB, "V3", END_FIELD, Some("F4")).is_err());
}

fn group_setting(doc: &Doc, id: &str) -> Value {
    view(doc, id).groups[0].clone()
}

#[test]
fn a_grid_is_grouped_by_a_select_as_the_web_app_groups_it() {
    let doc = database();
    group_view_by(&doc, DB, "V1", "F2", &["o1".to_string(), "o2".to_string()]).expect("grouped");
    let setting = group_setting(&doc, "V1");
    assert_eq!(setting["field_id"], "F2");
    assert_eq!(setting["ty"], 3);
    assert_eq!(setting["content"], "");
    assert!(setting["id"].as_str().unwrap().starts_with("g:"));
    assert_eq!(
        groups(&doc, "V1"),
        [
            ("F2".into(), true),
            ("o1".into(), true),
            ("o2".into(), true)
        ]
    );
    assert_eq!(
        view(&doc, "V1").layout_settings["0"][HIDE_EMPTY_GROUPS],
        true
    );
}

#[test]
fn a_timeline_grouped_by_a_number_gets_the_ten_ranges_from_0_to_100() {
    let doc = database();
    group_view_by(&doc, DB, "V4", "F5", &[]).expect("grouped");
    let setting = group_setting(&doc, "V4");
    let content: Value = serde_json::from_str(setting["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        content,
        json!({"hide_empty": false, "mode": 2, "range_start": "0", "range_end": "100",
               "range_interval": "10", "sort_descending": false})
    );
    let ids: Vec<String> = groups(&doc, "V4").into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids.len(), 13);
    assert_eq!(ids[..3], ["F5", "number_below_0", "number_interval_0_10"]);
    assert_eq!(
        ids[11..],
        ["number_interval_closed_90_100", "number_above_100"]
    );
    assert_eq!(
        view(&doc, "V4").layout_settings["8"][HIDE_EMPTY_GROUPS],
        true
    );
}

#[test]
fn number_groups_are_named_as_the_web_app_names_them() {
    assert_eq!(
        number_group_label("number_below_0").as_deref(),
        Some("Below 0")
    );
    assert_eq!(
        number_group_label("number_above_100").as_deref(),
        Some("Above 100")
    );
    assert_eq!(
        number_group_label("number_interval_10_20").as_deref(),
        Some("10–<20")
    );
    assert_eq!(
        number_group_label("number_interval_closed_90_100").as_deref(),
        Some("90–100")
    );
    assert_eq!(number_group_label("number_value_7").as_deref(), Some("7"));
    assert_eq!(
        number_group_label("number_range_0_10").as_deref(),
        Some("0 to 10")
    );
    assert_eq!(number_group_label("F5"), None);
}

#[test]
fn text_and_date_groupings_start_with_the_group_without_a_value() {
    assert_eq!(view_group_ids("F1", 0, &[]), ["F1"]);
    assert_eq!(view_group_ids("F3", 5, &[]), ["Yes", "No"]);
    let doc = database();
    group_view_by(&doc, DB, "V1", "F4", &[]).expect("grouped");
    assert_eq!(
        group_setting(&doc, "V1")["content"],
        "{\"hide_empty\":false,\"condition\":0}"
    );
}

#[test]
fn a_grid_is_not_grouped_by_a_field_the_web_app_does_not_offer_nor_is_a_calendar() {
    let doc = database();
    assert!(group_view_by(&doc, DB, "V1", "F6", &[]).is_err());
    assert!(group_view_by(&doc, DB, "V3", "F2", &[]).is_err());
    assert!(group_view_by(&doc, DB, "V2", "F2", &[]).is_err());
}

#[test]
fn the_grouping_of_a_grid_is_taken_away() {
    let doc = database();
    group_view_by(&doc, DB, "V1", "F2", &[]).expect("grouped");
    assert!(clear_view_grouping(&doc, DB, "V1").expect("cleared"));
    assert!(view(&doc, "V1").groups.is_empty());
    assert!(!clear_view_grouping(&doc, DB, "V1").expect("nothing to clear"));
}

#[test]
fn a_hidden_value_of_a_text_grouping_gets_its_own_group() {
    let doc = database();
    group_view_by(&doc, DB, "V1", "F1", &[]).expect("grouped");
    set_view_group_visible(&doc, DB, "V1", "Apple", false).expect("hidden");
    set_view_group_visible(&doc, DB, "V1", "F1", false).expect("hidden");
    assert_eq!(
        groups(&doc, "V1"),
        [("F1".into(), false), ("Apple".into(), false)]
    );
    set_view_group_visible(&doc, DB, "V1", "Apple", true).expect("shown");
    assert_eq!(groups(&doc, "V1")[1], ("Apple".into(), true));
}

#[test]
fn a_grid_shows_its_empty_groups_again_but_not_with_the_flag_of_a_board() {
    let doc = database();
    group_view_by(&doc, DB, "V1", "F2", &[]).expect("grouped");
    set_view_hide_empty(&doc, DB, "V1", false).expect("shown");
    assert_eq!(
        view(&doc, "V1").layout_settings["0"][HIDE_EMPTY_GROUPS],
        false
    );
    assert!(set_view_hide_empty(&doc, DB, "V2", true).is_err());
}

#[test]
fn a_new_date_condition_drops_the_groups_of_the_old_one() {
    let doc = database();
    group_view_by(&doc, DB, "V1", "F4", &[]).expect("grouped");
    set_view_group_visible(&doc, DB, "V1", "2026/12/01", false).expect("hidden");
    set_date_groups(&doc, DB, "V1", 3).expect("by month");
    assert_eq!(
        group_setting(&doc, "V1")["content"],
        "{\"hide_empty\":false,\"condition\":3}"
    );
    assert_eq!(groups(&doc, "V1"), [("F4".into(), true)]);
    group_view_by(&doc, DB, "V1", "F2", &[]).expect("grouped");
    assert!(set_date_groups(&doc, DB, "V1", 1).is_err());
}
