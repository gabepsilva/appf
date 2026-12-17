use appf_core::collab_fields::{database_fields, database_views, DatabaseView};
use appf_core::collab_view_settings::{
    change_layout, change_layout_settings, clear_view_groups, number, plain_map, set_option_color,
    LAYOUT_GALLERY, LAYOUT_GRID, LAYOUT_LIST,
};
use appf_core::collab_views::{group_board_by, LAYOUT_BOARD, LAYOUT_CALENDAR, LAYOUT_TIMELINE};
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
            ("F4", "Due", 2),
            ("F5", "Ends", 2),
        ] {
            let field = fields.insert(&mut txn, id, MapPrelim::default());
            field.insert(&mut txn, "id", id);
            field.insert(&mut txn, "name", name);
            field.insert(&mut txn, "ty", In::from(Any::from(kind)));
            let options = field.insert(&mut txn, "type_option", MapPrelim::default());
            let stored = options.insert(&mut txn, kind.to_string(), MapPrelim::default());
            if kind == 3 {
                let content = json!({"disable_color": false, "options": [
                    {"id": "o1", "name": "Open", "color": "Purple"},
                    {"id": "o2", "name": "Done", "color": "Pink"}]});
                stored.insert(&mut txn, "content", content.to_string());
            }
        }
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        for (id, layout) in [("V1", 0i64), ("V2", 1), ("V4", 8), ("V5", 4)] {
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

fn settings(doc: &Doc, id: &str, layout: i64) -> Value {
    view(doc, id).layout_settings[layout.to_string()].clone()
}

#[test]
fn a_grid_turned_into_a_board_gets_the_board_settings_and_keeps_its_groups_empty() {
    let doc = database();
    assert!(change_layout(&doc, DB, "V1", LAYOUT_BOARD, None).expect("changed"));
    assert_eq!(view(&doc, "V1").layout, LAYOUT_BOARD);
    assert_eq!(
        settings(&doc, "V1", LAYOUT_BOARD),
        json!({"hide_ungrouped_column": false, "hide_empty_groups": false, "collapse_hidden_groups": true})
    );
    assert!(!change_layout(&doc, DB, "V1", LAYOUT_BOARD, None).expect("same"));
}

#[test]
fn a_calendar_lays_rows_on_the_date_field_and_starts_on_a_month() {
    let doc = database();
    change_layout(&doc, DB, "V1", LAYOUT_CALENDAR, Some("F4")).expect("changed");
    assert_eq!(
        settings(&doc, "V1", LAYOUT_CALENDAR),
        json!({"field_id": "F4", "layout_ty": 0, "show_week_numbers": true, "show_weekends": true})
    );
    assert!(change_layout(&doc, DB, "V2", LAYOUT_CALENDAR, None).is_err());
}

#[test]
fn a_timeline_keeps_its_zoom_but_drops_an_end_field_that_is_now_the_start() {
    let doc = database();
    change_layout_settings(
        &doc,
        DB,
        "V4",
        LAYOUT_TIMELINE,
        &[
            ("field_id", Some(Any::from("F4"))),
            ("end_field_id", Some(Any::from("F5"))),
            ("layout_ty", Some(number(6))),
        ],
    )
    .expect("set");
    change_layout(&doc, DB, "V4", LAYOUT_GRID, None).expect("to grid");
    change_layout(&doc, DB, "V4", LAYOUT_TIMELINE, Some("F5")).expect("back");
    assert_eq!(
        settings(&doc, "V4", LAYOUT_TIMELINE),
        json!({"field_id": "F5", "layout_ty": 6})
    );
}

#[test]
fn a_board_turned_into_a_grid_loses_its_groups_but_a_board_turned_into_a_calendar_keeps_them() {
    let doc = database();
    let options = ["o1".to_string(), "o2".to_string()];
    group_board_by(&doc, DB, "V2", "F2", &options).expect("grouped");
    change_layout(&doc, DB, "V2", LAYOUT_CALENDAR, Some("F4")).expect("calendar");
    assert_eq!(view(&doc, "V2").groups.len(), 1);
    change_layout(&doc, DB, "V2", LAYOUT_BOARD, None).expect("board");
    change_layout(&doc, DB, "V2", LAYOUT_GRID, None).expect("grid");
    assert!(view(&doc, "V2").groups.is_empty());
}

#[test]
fn a_list_and_a_gallery_get_their_first_settings_and_a_list_has_no_groups() {
    let doc = database();
    change_layout(&doc, DB, "V1", LAYOUT_LIST, None).expect("list");
    assert_eq!(settings(&doc, "V1", LAYOUT_LIST)["display_mode"], json!(1));
    assert_eq!(
        settings(&doc, "V1", LAYOUT_LIST)["visible_field_ids"],
        json!([])
    );
    change_layout(&doc, DB, "V1", LAYOUT_GALLERY, None).expect("gallery");
    assert_eq!(
        settings(&doc, "V1", LAYOUT_GALLERY),
        json!({"show_cover": true, "fit_image": false, "card_size": 1, "card_width": 0, "card_preview": 0})
    );
}

#[test]
fn a_setting_is_written_or_taken_out_and_only_on_a_view_of_that_layout() {
    let doc = database();
    let calculation = plain_map(&[("type", number(4)), ("field_id", Any::from("F4"))]);
    change_layout_settings(
        &doc,
        DB,
        "V2",
        LAYOUT_BOARD,
        &[
            ("show_color_columns", Some(Any::Bool(true))),
            ("group_calculation", Some(calculation)),
        ],
    )
    .expect("set");
    let board = settings(&doc, "V2", LAYOUT_BOARD);
    assert_eq!(board["show_color_columns"], json!(true));
    assert_eq!(
        board["group_calculation"],
        json!({"type": 4, "field_id": "F4"})
    );
    change_layout_settings(
        &doc,
        DB,
        "V2",
        LAYOUT_BOARD,
        &[("show_color_columns", None)],
    )
    .expect("removed");
    assert!(settings(&doc, "V2", LAYOUT_BOARD)
        .get("show_color_columns")
        .is_none());
    assert!(change_layout_settings(&doc, DB, "V1", LAYOUT_BOARD, &[]).is_err());
}

#[test]
fn the_colour_of_an_option_changes_and_the_other_options_stay() {
    let doc = database();
    set_option_color(&doc, DB, "F2", "o2", "Green").expect("coloured");
    let fields = database_fields(&doc, DB).expect("fields");
    let status = fields.iter().find(|field| field.id == "F2").expect("F2");
    let content: Value =
        serde_json::from_str(status.option["content"].as_str().expect("text")).expect("json");
    assert_eq!(content["options"][0]["color"], "Purple");
    assert_eq!(content["options"][1]["color"], "Green");
    assert!(set_option_color(&doc, DB, "F2", "o9", "Green").is_err());
    assert!(set_option_color(&doc, DB, "F4", "o1", "Green").is_err());
}

#[test]
fn the_groups_of_a_view_are_cleared() {
    let doc = database();
    group_board_by(&doc, DB, "V2", "F2", &[]).expect("grouped");
    clear_view_groups(&doc, DB, "V2").expect("cleared");
    assert!(view(&doc, "V2").groups.is_empty());
}
