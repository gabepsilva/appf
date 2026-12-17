use appf_core::collab_fields::{
    database_views, place_field, set_calculation, set_field_setting, set_field_visibility,
    DatabaseView, HIDDEN,
};
use appf_core::collab_rows::Spot;
use serde_json::{json, Value};
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, Transact};

const DB: &str = "a0000003-0000-4000-8000-000000000003";

fn database() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        database.insert(&mut txn, "id", DB);
        let fields = database.insert(&mut txn, "fields", MapPrelim::default());
        for id in ["A", "B", "C", "D"] {
            let field = fields.insert(&mut txn, id, MapPrelim::default());
            field.insert(&mut txn, "id", id);
            field.insert(&mut txn, "name", id);
            field.insert(&mut txn, "ty", In::from(Any::from(0i64)));
        }
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        for id in ["V1", "V2"] {
            let view = views.insert(&mut txn, id, MapPrelim::default());
            view.insert(&mut txn, "id", id);
            view.insert(&mut txn, "layout", In::from(Any::from(0i64)));
            let orders: Vec<In> = ["A", "B", "C", "D"]
                .iter()
                .map(|id| {
                    In::from(serde_json::from_value::<Any>(json!({"id": id})).expect("an id"))
                })
                .collect();
            view.insert(&mut txn, "field_orders", ArrayPrelim::from(orders));
            let settings = view.insert(&mut txn, "field_settings", MapPrelim::default());
            let web_width = settings.insert(&mut txn, "B", MapPrelim::default());
            web_width.insert(&mut txn, "width", "250");
        }
    }
    doc
}

fn view(doc: &Doc, id: &str) -> DatabaseView {
    database_views(doc, DB)
        .expect("views")
        .into_iter()
        .find(|view| view.id == id)
        .expect(id)
}

fn calculations(doc: &Doc) -> Vec<Value> {
    view(doc, "V1")
        .calculations
        .into_iter()
        .map(|mut entry| {
            entry.as_object_mut().expect("an entry").remove("id");
            entry
        })
        .collect()
}

#[test]
fn a_field_moves_in_one_view_only() {
    let doc = database();
    let moved = place_field(&doc, DB, "V1", "D", &Spot::Before("B".into())).expect("moved");
    assert!(moved);
    assert_eq!(view(&doc, "V1").field_ids, ["A", "D", "B", "C"]);
    assert_eq!(view(&doc, "V2").field_ids, ["A", "B", "C", "D"]);
    let moved = place_field(&doc, DB, "V1", "A", &Spot::After("C".into())).expect("moved");
    assert!(moved);
    assert_eq!(view(&doc, "V1").field_ids, ["D", "B", "C", "A"]);
}

#[test]
fn a_field_put_where_it_is_changes_nothing() {
    let doc = database();
    let moved = place_field(&doc, DB, "V1", "B", &Spot::After("A".into())).expect("no move");
    assert!(!moved);
    assert!(place_field(&doc, DB, "V1", "B", &Spot::After("B".into())).is_err());
    assert!(place_field(&doc, DB, "V1", "B", &Spot::After("Z".into())).is_err());
}

#[test]
fn a_width_and_a_wrap_are_set_in_one_view_and_keep_the_visibility() {
    let doc = database();
    let views = ["V1".to_string()];
    set_field_visibility(&doc, DB, "C", &views, HIDDEN).expect("hidden");
    let changed =
        set_field_setting(&doc, DB, "C", &views, "width", &Any::from(320i64)).expect("width");
    assert_eq!(changed, 1);
    set_field_setting(&doc, DB, "C", &views, "wrap", &Any::Bool(true)).expect("wrap");
    assert_eq!(
        view(&doc, "V1").field_settings["C"],
        json!({"visibility": HIDDEN, "width": 320, "wrap": true})
    );
    assert_eq!(view(&doc, "V2").field_settings.get("C"), None);
}

#[test]
fn a_width_the_web_app_wrote_as_text_is_the_same_number() {
    let doc = database();
    let views = ["V1".to_string()];
    let changed =
        set_field_setting(&doc, DB, "B", &views, "width", &Any::from(250i64)).expect("width");
    assert_eq!(changed, 0);
    let changed =
        set_field_setting(&doc, DB, "A", &views, "width", &Any::from(150i64)).expect("width");
    assert_eq!(changed, 0);
}

#[test]
fn a_calculation_is_added_changed_in_place_and_taken_away() {
    let doc = database();
    set_calculation(&doc, DB, "V1", "B", Some((4, Any::from("30")))).expect("sum");
    set_calculation(&doc, DB, "V1", "A", Some((5, Any::from(3.0)))).expect("count");
    assert_eq!(
        calculations(&doc),
        [
            json!({"field_id": "B", "ty": 4, "calculation_value": "30"}),
            json!({"field_id": "A", "ty": 5, "calculation_value": 3}),
        ]
    );
    let first_id = view(&doc, "V1").calculations[0]["id"].clone();
    set_calculation(&doc, DB, "V1", "B", Some((0, Any::from("7.5")))).expect("average");
    assert_eq!(view(&doc, "V1").calculations[0]["id"], first_id);
    assert_eq!(view(&doc, "V1").calculations[0]["ty"], json!(0));
    set_calculation(&doc, DB, "V1", "B", None).expect("none");
    assert_eq!(
        calculations(&doc),
        [json!({"field_id": "A", "ty": 5, "calculation_value": 3})]
    );
    assert!(view(&doc, "V2").calculations.is_empty());
    assert!(set_calculation(&doc, DB, "V1", "Z", None).is_err());
}
