use appf_core::collab_edit::{
    add_select_options, delete_database_field, rename_database_field, row_in_views, FieldRemoval,
    RowInViews,
};
use appf_core::Error;
use serde_json::json;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, StateVector,
    Transact, TransactionMut,
};

const DEPTH: usize = 50_000;
const NESTED: &str = "holds a nested value where a plain one belongs";
const UNCHANGED: &str = "no changes were written";

fn state_vector(doc: &Doc) -> StateVector {
    doc.transact().state_vector()
}

fn nest_maps(txn: &mut TransactionMut, top: MapRef, depth: usize) {
    let mut map = top;
    for _ in 0..depth {
        map = map.insert(txn, "k", MapPrelim::default());
    }
}

fn put_deep_map(txn: &mut TransactionMut, map: &MapRef, key: &str) {
    let top = map.insert(txn, key, MapPrelim::default());
    nest_maps(txn, top, DEPTH);
}

fn plain(value: serde_json::Value) -> In {
    In::from(serde_json::from_value::<Any>(value).expect("an any"))
}

fn map_at(map: &MapRef, txn: &impl ReadTxn, key: &str) -> MapRef {
    match map.get(txn, key) {
        Some(Out::YMap(found)) => found,
        other => panic!("no map {key}: {other:?}"),
    }
}

fn array_at(map: &MapRef, txn: &impl ReadTxn, key: &str) -> ArrayRef {
    match map.get(txn, key) {
        Some(Out::YArray(found)) => found,
        other => panic!("no array {key}: {other:?}"),
    }
}

fn text_at(map: &MapRef, txn: &impl ReadTxn, key: &str) -> String {
    match map.get(txn, key) {
        Some(Out::Any(Any::String(text))) => text.to_string(),
        other => panic!("no text {key}: {other:?}"),
    }
}

struct Database {
    fields: MapRef,
    views: MapRef,
}

fn put_field(
    txn: &mut TransactionMut,
    fields: &MapRef,
    id: &str,
    name: &str,
    primary: bool,
) -> MapRef {
    let field = fields.insert(txn, id, MapPrelim::default());
    field.insert(txn, "id", id);
    field.insert(txn, "name", name);
    field.insert(txn, "is_primary", primary);
    field.insert(txn, "ty", In::from(Any::from(0i64)));
    field.insert(txn, "last_modified", In::from(Any::from(100i64)));
    let options = field.insert(txn, "type_option", MapPrelim::default());
    let option = options.insert(txn, "0", MapPrelim::default());
    option.insert(txn, "data", "");
    field
}

fn put_rule(txn: &mut TransactionMut, list: &ArrayRef, id: &str, field_id: &str) -> MapRef {
    let rule = list.push_back(txn, MapPrelim::default());
    rule.insert(txn, "id", id);
    rule.insert(txn, "field_id", field_id);
    rule.insert(txn, "condition", In::from(Any::from(0i64)));
    rule
}

fn put_view(txn: &mut TransactionMut, views: &MapRef, id: &str) -> MapRef {
    let view = views.insert(txn, id, MapPrelim::default());
    let orders = view.insert(txn, "field_orders", ArrayPrelim::default());
    for field in ["F1", "F2", "F3"] {
        orders.push_back(txn, plain(json!({"id": field})));
    }
    let settings = view.insert(txn, "field_settings", MapPrelim::default());
    for field in ["F1", "F2"] {
        let setting = settings.insert(txn, field, MapPrelim::default());
        setting.insert(txn, "width", In::from(Any::from(150i64)));
    }
    let filters = view.insert(txn, "filters", ArrayPrelim::default());
    put_rule(txn, &filters, "filter-1", "F1");
    put_rule(txn, &filters, "filter-2", "F2");
    put_rule(txn, &filters, "filter-3", "F2");
    let sorts = view.insert(txn, "sorts", ArrayPrelim::default());
    put_rule(txn, &sorts, "sort-1", "F2");
    put_rule(txn, &sorts, "sort-2", "F3");
    let groups = view.insert(txn, "groups", ArrayPrelim::default());
    put_rule(txn, &groups, "group-1", "F2");
    let rows = view.insert(txn, "row_orders", ArrayPrelim::default());
    rows.push_back(txn, plain(json!({"id": "R", "height": 60})));
    rows.push_back(
        txn,
        plain(json!({"id": "S", "height": 60, "is_deleted": true})),
    );
    view
}

fn database_doc(spoil: impl FnOnce(&Database, &mut TransactionMut)) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        let fields = database.insert(&mut txn, "fields", MapPrelim::default());
        put_field(&mut txn, &fields, "F1", "Name", true);
        put_field(&mut txn, &fields, "F2", "Count", false);
        put_field(&mut txn, &fields, "F3", "Note", false);
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        put_view(&mut txn, &views, "V1");
        put_view(&mut txn, &views, "V2");
        spoil(&Database { fields, views }, &mut txn);
    }
    doc
}

fn parts(doc: &Doc) -> Database {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let database = map_at(&root, &txn, "database");
    Database {
        fields: map_at(&database, &txn, "fields"),
        views: map_at(&database, &txn, "views"),
    }
}

fn ids_in(view: &MapRef, txn: &impl ReadTxn, list: &str, key: &str) -> Vec<String> {
    array_at(view, txn, list)
        .iter(txn)
        .map(|out| match out {
            Out::Any(Any::Map(entry)) => match entry.get(key) {
                Some(Any::String(id)) => id.to_string(),
                other => panic!("no {key}: {other:?}"),
            },
            Out::YMap(entry) => text_at(&entry, txn, key),
            other => panic!("unknown entry: {other:?}"),
        })
        .collect()
}

fn keys_of(map: &MapRef, txn: &impl ReadTxn) -> Vec<String> {
    let mut keys: Vec<String> = map.keys(txn).map(str::to_string).collect();
    keys.sort();
    keys
}

fn refused_as_nested_without_a_write(doc: &Doc) {
    let before = state_vector(doc);
    let err = delete_database_field(doc, "DB", "F2").expect_err("refused");
    let message = err.to_string();
    assert!(matches!(err, Error::Validation(_)), "{message}");
    assert!(message.contains(NESTED), "{message}");
    assert!(message.contains(UNCHANGED), "{message}");
    assert_eq!(state_vector(doc), before);
}

#[test]
fn deleting_a_field_removes_it_with_its_order_settings_filters_and_sorts_in_every_view() {
    let doc = database_doc(|_, _| {});
    let removal = delete_database_field(&doc, "DB", "F2").expect("deleted");
    assert_eq!(
        removal,
        FieldRemoval {
            views: 2,
            field_orders: 2,
            field_settings: 2,
            filters: 4,
            sorts: 2,
            groups_left: 2,
        }
    );
    let db = parts(&doc);
    let txn = doc.transact();
    assert_eq!(keys_of(&db.fields, &txn), ["F1", "F3"]);
    for view in ["V1", "V2"] {
        let view = map_at(&db.views, &txn, view);
        assert_eq!(ids_in(&view, &txn, "field_orders", "id"), ["F1", "F3"]);
        assert_eq!(
            keys_of(&map_at(&view, &txn, "field_settings"), &txn),
            ["F1"]
        );
        assert_eq!(ids_in(&view, &txn, "filters", "id"), ["filter-1"]);
        assert_eq!(ids_in(&view, &txn, "sorts", "id"), ["sort-2"]);
        assert_eq!(ids_in(&view, &txn, "groups", "id"), ["group-1"]);
        assert_eq!(ids_in(&view, &txn, "row_orders", "id"), ["R", "S"]);
    }
}

#[test]
fn deleting_a_field_that_no_view_names_still_removes_the_field() {
    let doc = database_doc(|db, txn| {
        put_field(txn, &db.fields, "F9", "Loose", false);
    });
    let removal = delete_database_field(&doc, "DB", "F9").expect("deleted");
    assert_eq!(
        removal,
        FieldRemoval {
            views: 2,
            ..FieldRemoval::default()
        }
    );
    let db = parts(&doc);
    let txn = doc.transact();
    assert_eq!(keys_of(&db.fields, &txn), ["F1", "F2", "F3"]);
}

#[test]
fn deleting_the_primary_field_is_refused_and_writes_nothing() {
    let doc = database_doc(|_, _| {});
    let before = state_vector(&doc);
    let err = delete_database_field(&doc, "DB", "F1").expect_err("refused");
    assert!(matches!(err, Error::Validation(_)), "{err}");
    assert!(err.to_string().contains("primary field"), "{err}");
    assert_eq!(state_vector(&doc), before);
}

#[test]
fn deleting_a_field_the_database_does_not_have_is_refused_and_writes_nothing() {
    let doc = database_doc(|_, _| {});
    let before = state_vector(&doc);
    let err = delete_database_field(&doc, "DB", "F7").expect_err("refused");
    assert!(matches!(err, Error::Validation(_)), "{err}");
    assert!(err.to_string().contains("has no field F7"), "{err}");
    assert_eq!(state_vector(&doc), before);
}

#[test]
fn deleting_a_field_whose_type_option_is_a_map_nested_50_000_deep_is_refused_and_writes_nothing() {
    let doc = database_doc(|db, txn| {
        let field = map_at(&db.fields, txn, "F2");
        let options = map_at(&field, txn, "type_option");
        put_deep_map(txn, &options, "1");
    });
    refused_as_nested_without_a_write(&doc);
}

#[test]
fn deleting_a_field_whose_name_is_a_map_nested_50_000_deep_is_refused_and_writes_nothing() {
    let doc = database_doc(|db, txn| {
        let field = map_at(&db.fields, txn, "F2");
        put_deep_map(txn, &field, "name");
    });
    refused_as_nested_without_a_write(&doc);
}

#[test]
fn deleting_a_field_whose_view_settings_are_nested_50_000_deep_is_refused_and_writes_nothing() {
    let doc = database_doc(|db, txn| {
        let view = map_at(&db.views, txn, "V2");
        let settings = map_at(&view, txn, "field_settings");
        put_deep_map(txn, &settings, "F2");
    });
    refused_as_nested_without_a_write(&doc);
}

#[test]
fn deleting_a_field_whose_filter_holds_a_map_nested_50_000_deep_is_refused_and_writes_nothing() {
    let doc = database_doc(|db, txn| {
        let view = map_at(&db.views, txn, "V1");
        let filters = array_at(&view, txn, "filters");
        let filter = put_rule(txn, &filters, "filter-9", "F2");
        put_deep_map(txn, &filter, "children");
    });
    refused_as_nested_without_a_write(&doc);
}

#[test]
fn deleting_a_field_whose_sort_holds_a_map_nested_50_000_deep_is_refused_and_writes_nothing() {
    let doc = database_doc(|db, txn| {
        let view = map_at(&db.views, txn, "V1");
        let sorts = array_at(&view, txn, "sorts");
        let sort = put_rule(txn, &sorts, "sort-9", "F2");
        put_deep_map(txn, &sort, "extra");
    });
    refused_as_nested_without_a_write(&doc);
}

#[test]
fn deleting_a_field_leaves_values_nested_50_000_deep_of_other_fields_in_place() {
    let doc = database_doc(|db, txn| {
        let other = map_at(&db.fields, txn, "F3");
        put_deep_map(txn, &other, "icon");
        let view = map_at(&db.views, txn, "V1");
        let filters = array_at(&view, txn, "filters");
        let filter = put_rule(txn, &filters, "filter-9", "F3");
        put_deep_map(txn, &filter, "children");
        let settings = map_at(&view, txn, "field_settings");
        put_deep_map(txn, &settings, "F3");
    });
    let removal = delete_database_field(&doc, "DB", "F2").expect("deleted");
    assert_eq!(removal.filters, 4);
    let db = parts(&doc);
    let txn = doc.transact();
    assert_eq!(keys_of(&db.fields, &txn), ["F1", "F3"]);
    let view = map_at(&db.views, &txn, "V1");
    assert_eq!(
        ids_in(&view, &txn, "filters", "id"),
        ["filter-1", "filter-9"]
    );
    assert_eq!(
        keys_of(&map_at(&view, &txn, "field_settings"), &txn),
        ["F1", "F3"]
    );
    assert!(matches!(
        map_at(&db.fields, &txn, "F3").get(&txn, "icon"),
        Some(Out::YMap(_))
    ));
}

#[test]
fn renaming_a_field_sets_the_name_and_keeps_a_number_stamp_a_number() {
    let doc = database_doc(|_, _| {});
    rename_database_field(&doc, "DB", "F2", "Amount").expect("renamed");
    let db = parts(&doc);
    let txn = doc.transact();
    let field = map_at(&db.fields, &txn, "F2");
    assert_eq!(text_at(&field, &txn, "name"), "Amount");
    let stamp = match field.get(&txn, "last_modified") {
        Some(Out::Any(any @ Any::Number(_))) => serde_json::to_value(&any).expect("json"),
        other => panic!("the stamp is no number: {other:?}"),
    };
    assert!(stamp.as_i64().expect("a whole number") > 100, "{stamp}");
    assert_eq!(
        text_at(&map_at(&db.fields, &txn, "F1"), &txn, "name"),
        "Name"
    );
    assert_eq!(
        text_at(&map_at(&db.fields, &txn, "F3"), &txn, "name"),
        "Note"
    );
}

#[test]
fn renaming_a_field_keeps_a_text_stamp_a_text() {
    let doc = database_doc(|db, txn| {
        let field = map_at(&db.fields, txn, "F2");
        field.insert(txn, "last_modified", "100");
    });
    rename_database_field(&doc, "DB", "F2", "Amount").expect("renamed");
    let db = parts(&doc);
    let txn = doc.transact();
    let field = map_at(&db.fields, &txn, "F2");
    assert_eq!(text_at(&field, &txn, "name"), "Amount");
    let stamp: i64 = text_at(&field, &txn, "last_modified")
        .parse()
        .expect("a number as text");
    assert!(stamp > 100);
}

#[test]
fn renaming_a_field_whose_name_is_a_map_nested_50_000_deep_is_refused_and_writes_nothing() {
    let doc = database_doc(|db, txn| {
        let field = map_at(&db.fields, txn, "F2");
        put_deep_map(txn, &field, "name");
    });
    let before = state_vector(&doc);
    let err = rename_database_field(&doc, "DB", "F2", "Amount").expect_err("refused");
    let message = err.to_string();
    assert!(matches!(err, Error::Validation(_)), "{message}");
    assert!(message.contains(NESTED), "{message}");
    assert!(message.contains(UNCHANGED), "{message}");
    assert_eq!(state_vector(&doc), before);
}

#[test]
fn renaming_a_field_whose_stamp_is_a_map_nested_50_000_deep_is_refused_and_writes_nothing() {
    let doc = database_doc(|db, txn| {
        let field = map_at(&db.fields, txn, "F2");
        put_deep_map(txn, &field, "last_modified");
    });
    let before = state_vector(&doc);
    let err = rename_database_field(&doc, "DB", "F2", "Amount").expect_err("refused");
    assert!(err.to_string().contains(NESTED), "{err}");
    assert_eq!(state_vector(&doc), before);
}

#[test]
fn renaming_a_field_the_database_does_not_have_is_refused_and_writes_nothing() {
    let doc = database_doc(|_, _| {});
    let before = state_vector(&doc);
    let err = rename_database_field(&doc, "DB", "F7", "Amount").expect_err("refused");
    assert!(matches!(err, Error::Validation(_)), "{err}");
    assert_eq!(state_vector(&doc), before);
}

#[test]
fn a_row_is_counted_as_shown_hidden_or_absent_per_view() {
    let doc = database_doc(|db, txn| {
        let extra = db.views.insert(txn, "V3", MapPrelim::default());
        extra.insert(txn, "row_orders", ArrayPrelim::default());
    });
    assert_eq!(
        row_in_views(&doc, "R", "DB").expect("read"),
        RowInViews {
            views: 3,
            shown: 2,
            hidden: 0
        }
    );
    assert_eq!(
        row_in_views(&doc, "S", "DB").expect("read"),
        RowInViews {
            views: 3,
            shown: 0,
            hidden: 2
        }
    );
    assert_eq!(
        row_in_views(&doc, "T", "DB").expect("read"),
        RowInViews {
            views: 3,
            shown: 0,
            hidden: 0
        }
    );
}

#[test]
fn a_collab_without_a_database_map_is_an_error_for_every_database_edit() {
    let doc = Doc::new();
    assert!(row_in_views(&doc, "R", "DB").is_err());
    assert!(delete_database_field(&doc, "DB", "F2").is_err());
    assert!(rename_database_field(&doc, "DB", "F2", "Amount").is_err());
}

fn select_doc(content: Option<&str>, spoil: impl FnOnce(&MapRef, &mut TransactionMut)) -> Doc {
    database_doc(|database, txn| {
        let field = map_at(&database.fields, txn, "F2");
        field.insert(txn, "ty", In::from(Any::from(3i64)));
        field.remove(txn, "type_option");
        if let Some(content) = content {
            let options = field.insert(txn, "type_option", MapPrelim::default());
            let option = options.insert(txn, "3", MapPrelim::default());
            option.insert(txn, "content", content);
        }
        let view = map_at(&database.views, txn, "V1");
        let groups = array_at(&view, txn, "groups");
        let group = match groups.get(txn, 0) {
            Some(Out::YMap(group)) => group,
            other => panic!("no group: {other:?}"),
        };
        let columns = group.insert(txn, "groups", ArrayPrelim::default());
        let column = columns.push_back(txn, MapPrelim::default());
        column.insert(txn, "id", "F2");
        column.insert(txn, "visible", true);
        spoil(&field, txn);
    })
}

fn option_content(doc: &Doc) -> serde_json::Value {
    let database = parts(doc);
    let txn = doc.transact();
    let field = map_at(&database.fields, &txn, "F2");
    let options = map_at(&field, &txn, "type_option");
    let option = map_at(&options, &txn, "3");
    serde_json::from_str(&text_at(&option, &txn, "content")).expect("json")
}

fn board_columns(doc: &Doc, view: &str) -> Vec<String> {
    let database = parts(doc);
    let txn = doc.transact();
    let view = map_at(&database.views, &txn, view);
    let groups = array_at(&view, &txn, "groups");
    let group = match groups.get(&txn, 0) {
        Some(Out::YMap(group)) => group,
        other => panic!("no group: {other:?}"),
    };
    match group.get(&txn, "groups") {
        Some(Out::YArray(_)) => ids_in(&group, &txn, "groups", "id"),
        _ => Vec::new(),
    }
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| name.to_string()).collect()
}

const ONE_OPTION: &str =
    r#"{"disable_color":true,"options":[{"id":"o1","name":"red","color":"Purple"}]}"#;

#[test]
fn adding_options_appends_them_with_new_ids_and_the_least_used_colours() {
    let doc = select_doc(Some(ONE_OPTION), |_, _| {});
    let added = add_select_options(&doc, "DB", "F2", &names(&["green", " blue "])).expect("added");
    assert_eq!(added.existing, Vec::<String>::new());
    assert_eq!(added.added.len(), 2);
    let content = option_content(&doc);
    assert_eq!(content["disable_color"], true);
    let options = content["options"].as_array().expect("a list");
    assert_eq!(options.len(), 3);
    assert_eq!(
        options[0],
        json!({"id": "o1", "name": "red", "color": "Purple"})
    );
    assert_eq!(options[1]["name"], "green");
    assert_eq!(options[1]["color"], "Pink");
    assert_eq!(options[2]["name"], "blue");
    assert_eq!(options[2]["color"], "LightPink");
    assert_eq!(options[1]["id"], added.added[0].id.as_str());
    assert_eq!(options[2]["id"], added.added[1].id.as_str());
    assert_ne!(options[1]["id"], options[2]["id"]);
    assert_ne!(options[1]["id"], "o1");
}

#[test]
fn adding_options_gives_each_new_option_a_column_in_a_board_grouped_by_the_field() {
    let doc = select_doc(Some(ONE_OPTION), |_, _| {});
    let added = add_select_options(&doc, "DB", "F2", &names(&["green"])).expect("added");
    assert_eq!(added.board_columns, 1);
    assert_eq!(
        board_columns(&doc, "V1"),
        vec!["F2".to_string(), added.added[0].id.clone()]
    );
    assert_eq!(board_columns(&doc, "V2"), Vec::<String>::new());
}

#[test]
fn adding_an_option_the_field_already_has_writes_nothing() {
    let doc = select_doc(Some(ONE_OPTION), |_, _| {});
    let before = state_vector(&doc);
    let added = add_select_options(&doc, "DB", "F2", &names(&["red", "red"])).expect("ok");
    assert_eq!(added.added, Vec::new());
    assert_eq!(added.existing, names(&["red"]));
    assert_eq!(added.board_columns, 0);
    assert_eq!(state_vector(&doc), before);
}

#[test]
fn adding_the_same_new_name_twice_adds_one_option() {
    let doc = select_doc(Some(ONE_OPTION), |_, _| {});
    let added = add_select_options(&doc, "DB", "F2", &names(&["green", "green"])).expect("ok");
    assert_eq!(added.added.len(), 1);
    assert_eq!(added.existing, names(&["green"]));
    assert_eq!(
        option_content(&doc)["options"]
            .as_array()
            .expect("a list")
            .len(),
        2
    );
}

#[test]
fn adding_an_option_to_a_select_field_without_a_type_option_makes_the_option_list() {
    let doc = select_doc(None, |_, _| {});
    let added = add_select_options(&doc, "DB", "F2", &names(&["alpha"])).expect("added");
    let content = option_content(&doc);
    assert_eq!(content["disable_color"], false);
    assert_eq!(
        content["options"],
        json!([{"id": added.added[0].id, "name": "alpha", "color": "Purple"}])
    );
}

#[test]
fn adding_an_option_to_a_field_that_is_not_a_select_field_is_refused_and_writes_nothing() {
    let doc = database_doc(|_, _| {});
    let before = state_vector(&doc);
    let err = add_select_options(&doc, "DB", "F3", &names(&["alpha"])).expect_err("refused");
    assert!(matches!(err, Error::Validation(_)), "{err}");
    assert!(err.to_string().contains("not a select"), "{err}");
    assert_eq!(state_vector(&doc), before);
}

#[test]
fn adding_an_option_with_an_empty_name_is_refused_and_writes_nothing() {
    let doc = select_doc(Some(ONE_OPTION), |_, _| {});
    let before = state_vector(&doc);
    let err = add_select_options(&doc, "DB", "F2", &names(&["green", "  "])).expect_err("refused");
    assert!(err.to_string().contains("must not be empty"), "{err}");
    assert_eq!(state_vector(&doc), before);
}

#[test]
fn adding_an_option_when_the_option_list_is_a_map_nested_50_000_deep_is_refused_and_writes_nothing()
{
    let doc = select_doc(Some(ONE_OPTION), |field, txn| {
        let options = map_at(field, txn, "type_option");
        let option = map_at(&options, txn, "3");
        put_deep_map(txn, &option, "content");
    });
    let before = state_vector(&doc);
    let err = add_select_options(&doc, "DB", "F2", &names(&["green"])).expect_err("refused");
    let message = err.to_string();
    assert!(message.contains(NESTED), "{message}");
    assert!(message.contains(UNCHANGED), "{message}");
    assert_eq!(state_vector(&doc), before);
}

#[test]
fn adding_an_option_when_the_option_list_is_not_json_is_refused_and_writes_nothing() {
    let doc = select_doc(Some("not json"), |_, _| {});
    let before = state_vector(&doc);
    let err = add_select_options(&doc, "DB", "F2", &names(&["green"])).expect_err("refused");
    assert!(err.to_string().contains("no changes were written"), "{err}");
    assert_eq!(state_vector(&doc), before);
}
