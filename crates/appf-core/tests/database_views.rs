use appf_core::collab_edit::{
    FIELD_TYPE_CHECKBOX, FIELD_TYPE_FORMULA, FIELD_TYPE_NUMBER, FIELD_TYPE_RICH_TEXT,
    FIELD_TYPE_SINGLE_SELECT,
};
use appf_core::collab_fields::{
    add_database_field, change_row_cells, change_type_option, database_fields, database_views,
    default_type_option, duplicate_database_field, row_json, set_field_visibility, CellChange,
    DatabaseView, NewCell, TypeOptionChange, HIDDEN, SHOWN,
};
use appf_core::collab_views::{
    add_filter, form_questions, remove_filters, remove_sorts, set_question_required, set_sort,
};
use serde_json::{json, Map as JsonMap, Value};
use yrs::{Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, Transact};

const DB: &str = "a0000002-0000-4000-8000-000000000002";
const ROW: &str = "a0000004-0000-4000-8000-000000000004";

fn plain(value: Value) -> In {
    In::from(serde_json::from_value::<Any>(value).expect("an any"))
}

fn database() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        database.insert(&mut txn, "id", DB);
        let fields = database.insert(&mut txn, "fields", MapPrelim::default());
        for (id, name, primary) in [("F1", "Name", true), ("F2", "Count", false)] {
            let field = fields.insert(&mut txn, id, MapPrelim::default());
            field.insert(&mut txn, "id", id);
            field.insert(&mut txn, "name", name);
            field.insert(&mut txn, "is_primary", primary);
            field.insert(&mut txn, "ty", In::from(Any::from(i64::from(!primary))));
            field.insert(&mut txn, "type_option", MapPrelim::default());
        }
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        for (id, layout) in [("V1", 0i64), ("V2", 7)] {
            let view = views.insert(&mut txn, id, MapPrelim::default());
            view.insert(&mut txn, "id", id);
            view.insert(&mut txn, "name", id);
            view.insert(&mut txn, "layout", In::from(Any::from(layout)));
            let orders = view.insert(&mut txn, "field_orders", ArrayPrelim::default());
            for field in ["F1", "F2"] {
                orders.push_back(&mut txn, plain(json!({"id": field})));
            }
            view.insert(&mut txn, "field_settings", MapPrelim::default());
            let rows = view.insert(&mut txn, "row_orders", ArrayPrelim::default());
            rows.push_back(&mut txn, plain(json!({"id": ROW, "height": 60})));
        }
    }
    doc
}

fn row() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let row = root.insert(&mut txn, "data", MapPrelim::default());
        row.insert(&mut txn, "id", ROW);
        row.insert(&mut txn, "database_id", DB);
        let cells = row.insert(&mut txn, "cells", MapPrelim::default());
        let cell = cells.insert(&mut txn, "F2", MapPrelim::default());
        cell.insert(&mut txn, "data", "5");
        cell.insert(&mut txn, "field_type", In::from(Any::from(1i64)));
    }
    doc
}

fn view(doc: &Doc, id: &str) -> DatabaseView {
    let views = database_views(doc, DB).expect("views");
    views.into_iter().find(|view| view.id == id).expect(id)
}

fn filter(condition: i64, content: &str) -> JsonMap<String, Value> {
    let entries = json!({"ty": 1, "condition": condition, "content": content});
    entries.as_object().cloned().expect("a map")
}

#[test]
fn a_new_field_is_in_every_view_and_keeps_its_settings() {
    let doc = database();
    let option = json!({"expression": "prop(\"F2\") * 2", "format": 1});
    let id = add_database_field(&doc, DB, "Twice", FIELD_TYPE_FORMULA, &option).expect("a field");
    let fields = database_fields(&doc, DB).expect("fields");
    let made = fields.iter().find(|field| field.id == id).expect("made");
    assert_eq!((made.name.as_str(), made.field_type), ("Twice", 19));
    assert_eq!(made.option, option);
    for name in ["V1", "V2"] {
        assert!(view(&doc, name).field_ids.contains(&id), "{name}");
    }
}

#[test]
fn a_field_takes_a_new_type_and_keeps_the_settings_of_the_old_one() {
    let doc = database();
    let new_option = default_type_option(FIELD_TYPE_SINGLE_SELECT);
    for (field_type, set) in [
        (FIELD_TYPE_NUMBER, json!({"format": 3})),
        (FIELD_TYPE_SINGLE_SELECT, new_option.clone()),
    ] {
        let change = TypeOptionChange {
            field_type,
            set: &set,
            remove: &[],
            becomes_the_type: field_type == FIELD_TYPE_SINGLE_SELECT,
        };
        change_type_option(&doc, DB, "F2", &change).expect("changed");
    }
    let fields = database_fields(&doc, DB).expect("fields");
    let field = fields.iter().find(|field| field.id == "F2").expect("F2");
    assert_eq!(field.field_type, FIELD_TYPE_SINGLE_SELECT);
    assert_eq!(field.option, new_option);
    assert_eq!(field.options_by_type["1"]["format"], 3);
}

#[test]
fn a_field_is_hidden_in_the_views_named() {
    let doc = database();
    let only = ["V1".to_string()];
    assert_eq!(
        set_field_visibility(&doc, DB, "F2", &only, HIDDEN).expect("hidden"),
        1
    );
    assert_eq!(view(&doc, "V1").hidden_fields, ["F2"]);
    assert!(view(&doc, "V2").hidden_fields.is_empty());
    assert_eq!(
        set_field_visibility(&doc, DB, "F2", &only, HIDDEN).expect("again"),
        0
    );
    set_field_visibility(&doc, DB, "F2", &only, SHOWN).expect("shown");
    assert!(view(&doc, "V1").hidden_fields.is_empty());
}

#[test]
fn a_copy_of_a_field_stands_next_to_it() {
    let doc = database();
    let id = duplicate_database_field(&doc, DB, "F1", "Name (copy)").expect("a copy");
    assert_eq!(view(&doc, "V1").field_ids, ["F1", id.as_str(), "F2"]);
    let fields = database_fields(&doc, DB).expect("fields");
    let copy = fields.iter().find(|field| field.id == id).expect("copy");
    assert!(!copy.primary);
    assert_eq!(copy.name, "Name (copy)");
}

#[test]
fn a_view_has_one_sort_for_each_field() {
    let doc = database();
    let first = set_sort(&doc, DB, "V1", "F2", false).expect("a sort");
    set_sort(&doc, DB, "V1", "F1", false).expect("a sort");
    let again = set_sort(&doc, DB, "V1", "F2", true).expect("a sort");
    assert_eq!(first, again);
    let sorts = view(&doc, "V1").sorts;
    assert_eq!(sorts.len(), 2);
    assert_eq!(sorts[0]["condition"], 1);
    assert_eq!(remove_sorts(&doc, DB, "V1", Some("F1")).expect("gone"), 1);
    assert_eq!(remove_sorts(&doc, DB, "V1", None).expect("gone"), 1);
    assert!(view(&doc, "V1").sorts.is_empty());
    assert!(set_sort(&doc, DB, "V1", "F9", true).is_err());
}

#[test]
fn filters_are_added_and_taken_away_one_by_one() {
    let doc = database();
    let first = add_filter(&doc, DB, "V1", "F2", &filter(2, "5")).expect("a filter");
    let second = add_filter(&doc, DB, "V1", "F2", &filter(3, "9")).expect("a filter");
    assert!(!first.joined_by_or);
    let filters = view(&doc, "V1").filters;
    assert_eq!(filters.len(), 2);
    assert_eq!(filters[0]["content"], "5");
    assert_eq!(filters[0]["filter_type"], 2);
    let is_first = |filter: &Value| filter["id"] == json!(first.id);
    assert_eq!(remove_filters(&doc, DB, "V1", &is_first).expect("gone"), 1);
    assert_eq!(view(&doc, "V1").filters[0]["id"], json!(second.id));
}

#[test]
fn a_filter_joins_the_group_the_view_has() {
    let doc = database();
    {
        let root = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let database = root.get(&txn, "database").expect("a database");
        let views = database
            .cast::<yrs::MapRef>()
            .expect("a map")
            .get(&txn, "views")
            .expect("views");
        let view = views
            .cast::<yrs::MapRef>()
            .expect("a map")
            .get(&txn, "V1")
            .expect("V1");
        let view = view.cast::<yrs::MapRef>().expect("a map");
        let filters = view.insert(&mut txn, "filters", ArrayPrelim::default());
        let group = filters.push_back(&mut txn, MapPrelim::default());
        group.insert(&mut txn, "id", "group");
        group.insert(&mut txn, "filter_type", In::from(Any::from(1i64)));
        group.insert(&mut txn, "children", ArrayPrelim::default());
    }
    let added = add_filter(&doc, DB, "V1", "F2", &filter(2, "5")).expect("a filter");
    assert!(added.joined_by_or);
    let filters = view(&doc, "V1").filters;
    assert_eq!(filters.len(), 1);
    assert_eq!(filters[0]["children"][0]["id"], json!(added.id));
    let is_added = |filter: &Value| filter["id"] == json!(added.id);
    assert_eq!(remove_filters(&doc, DB, "V1", &is_added).expect("gone"), 1);
    assert!(view(&doc, "V1").filters.is_empty());
}

#[test]
fn a_question_of_a_form_becomes_required_and_optional_again() {
    let doc = database();
    let asked = |doc: &Doc| {
        let form = view(doc, "V2");
        form_questions(&form.form_fields, &form.field_ids)
            .into_iter()
            .map(|question| (question.field_id, question.required))
            .collect::<Vec<_>>()
    };
    let questions = |second| vec![("F1".to_string(), false), ("F2".to_string(), second)];
    assert_eq!(asked(&doc), questions(false));
    set_question_required(&doc, DB, "V2", "F2", true).expect("required");
    assert_eq!(asked(&doc), questions(true));
    set_question_required(&doc, DB, "V2", "F2", false).expect("optional");
    assert_eq!(asked(&doc), questions(false));
    let refused = set_question_required(&doc, DB, "V1", "F2", true).expect_err("a grid");
    assert!(refused.to_string().contains("is not a form"));
}

#[test]
fn cells_are_rewritten_copied_and_taken_away() {
    let doc = row();
    let change = |field_id: &str, field_type: i64, cell: NewCell| CellChange {
        field_id: field_id.into(),
        field_type,
        cell,
    };
    let text = json!({"data": "five"}).as_object().cloned().expect("a map");
    let changes = [
        change("F3", FIELD_TYPE_NUMBER, NewCell::CopyOf("F2".into())),
        change("F2", FIELD_TYPE_RICH_TEXT, NewCell::Entries(text)),
        change("F4", FIELD_TYPE_CHECKBOX, NewCell::Gone),
    ];
    assert_eq!(
        change_row_cells(&doc, DB, ROW, &changes).expect("changed"),
        2
    );
    let stored = row_json(&doc, ROW).expect("a row");
    assert_eq!(stored["cells"]["F3"]["data"], "5");
    assert_eq!(stored["cells"]["F2"]["data"], "five");
    assert_eq!(stored["cells"]["F2"]["field_type"], 0);
    let gone = [change("F2", FIELD_TYPE_RICH_TEXT, NewCell::Gone)];
    assert_eq!(change_row_cells(&doc, DB, ROW, &gone).expect("changed"), 1);
    assert!(row_json(&doc, ROW).expect("a row")["cells"]
        .get("F2")
        .is_none());
    let other = "b0000002-0000-4000-8000-000000000002";
    assert!(change_row_cells(&doc, other, ROW, &gone).is_err());
}
