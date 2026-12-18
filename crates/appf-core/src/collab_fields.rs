use serde_json::{json, Map as JsonMap, Value};
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Number, Out, ReadTxn,
    Transact,
};

use crate::collab::refuse_nested_value;
use crate::collab_edit::{
    database_map, entries_of_field, expect_map, field_of_database, new_short_id, not_as_expected,
    now_unix, refuse_deep_field, stored_number, value_to_in, Stamp, FIELD_TYPE_CREATED_TIME,
    FIELD_TYPE_FORMULA, FIELD_TYPE_LAST_EDITED_TIME, FIELD_TYPE_MEDIA, FIELD_TYPE_MULTI_SELECT,
    FIELD_TYPE_NUMBER, FIELD_TYPE_PERSON, FIELD_TYPE_RELATION, FIELD_TYPE_ROLLUP,
    FIELD_TYPE_SINGLE_SELECT, FIELD_TYPE_SUMMARY, FIELD_TYPE_TRANSLATE, FIELD_TYPE_URL,
};
use crate::collab_rows::{move_entry, shown_index, Spot};
use crate::error::{Error, Result};

pub const SHOWN: i64 = 0;
pub const HIDDEN: i64 = 2;
pub const DEFAULT_WIDTH: i64 = 150;
pub const COUNT_OF_A_ROLLUP: i64 = 5;
pub const FIELD_DATE_STYLE_KEYS: [&str; 2] = ["date_format_v2", "date_format"];
pub const FIELD_TIME_STYLE_KEYS: [&str; 2] = ["time_format_v2", "time_format"];

const RECIPROCAL_ENTRIES: [&str; 2] = ["reciprocal_field_id", "reciprocal_field_name"];

#[derive(Debug, Clone, PartialEq)]
pub struct DatabaseField {
    pub id: String,
    pub name: String,
    pub field_type: i64,
    pub primary: bool,
    pub option: Value,
    pub options_by_type: Value,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DatabaseView {
    pub id: String,
    pub name: String,
    pub layout: i64,
    pub field_ids: Vec<String>,
    pub hidden_fields: Vec<String>,
    pub row_ids: Vec<String>,
    pub filters: Vec<Value>,
    pub sorts: Vec<Value>,
    pub form_fields: Value,
    pub groups: Vec<Value>,
    pub layout_settings: Value,
    pub is_inline: bool,
    pub embedded: bool,
    pub field_settings: Value,
    pub calculations: Vec<Value>,
}

pub fn put_date_and_time_styles(
    option: &mut JsonMap<String, Value>,
    date_style: Option<i64>,
    time_style: Option<i64>,
) {
    for (keys, style) in [
        (FIELD_DATE_STYLE_KEYS, date_style),
        (FIELD_TIME_STYLE_KEYS, time_style),
    ] {
        if let Some(style) = style {
            for key in keys {
                option.insert(key.into(), json!(style));
            }
        }
    }
}

pub fn default_type_option(field_type: i64) -> Value {
    match field_type {
        FIELD_TYPE_NUMBER => json!({"format": 0}),
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT => {
            json!({"content": json!({"disable_color": false, "options": []}).to_string()})
        }
        FIELD_TYPE_URL => json!({"url": "", "content": ""}),
        FIELD_TYPE_RELATION => {
            json!({"database_id": "", "is_two_way": false, "source_limit": 0, "target_limit": 0})
        }
        FIELD_TYPE_SUMMARY => json!({"auto_fill": false}),
        FIELD_TYPE_TRANSLATE => json!({"auto_fill": false, "language": 1}),
        FIELD_TYPE_MEDIA => json!({"content": json!({"hide_file_names": true}).to_string()}),
        FIELD_TYPE_PERSON => json!({
            "is_single_select": false,
            "fill_with_creator": false,
            "disable_notification": false,
            "persons": "[]",
        }),
        FIELD_TYPE_ROLLUP => json!({
            "relation_field_id": "",
            "target_field_id": "",
            "calculation_type": COUNT_OF_A_ROLLUP,
            "show_as": 0,
            "condition_value": "",
        }),
        FIELD_TYPE_FORMULA => json!({"expression": "", "format": 0}),
        FIELD_TYPE_CREATED_TIME | FIELD_TYPE_LAST_EDITED_TIME => json!({"include_time": true}),
        _ => json!({}),
    }
}

fn json_of(out: &Out, txn: &impl ReadTxn) -> Value {
    use yrs::types::ToJson;
    serde_json::to_value(out.to_json(txn)).unwrap_or(Value::Null)
}

fn text_of(map: &MapRef, txn: &impl ReadTxn, key: &str) -> String {
    match map.get(txn, key) {
        Some(Out::Any(Any::String(text))) => text.to_string(),
        _ => String::new(),
    }
}

fn ids_in(view: &MapRef, txn: &impl ReadTxn, key: &str) -> Vec<String> {
    let Some(Out::YArray(list)) = view.get(txn, key) else {
        return Vec::new();
    };
    list.iter(txn)
        .map(|out| json_of(&out, txn))
        .filter(|entry| entry.get("is_deleted") != Some(&json!(true)))
        .filter_map(|entry| Some(entry.get("id")?.as_str()?.to_string()))
        .collect()
}

fn items_in(view: &MapRef, txn: &impl ReadTxn, key: &str) -> Vec<Value> {
    match view.get(txn, key) {
        Some(Out::YArray(list)) => list.iter(txn).map(|out| json_of(&out, txn)).collect(),
        _ => Vec::new(),
    }
}

pub fn database_fields(doc: &Doc, database_id: &str) -> Result<Vec<DatabaseField>> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let database = database_map(&root, &txn, database_id)?;
    let Some(Out::YMap(fields)) = database.get(&txn, "fields") else {
        return Ok(Vec::new());
    };
    let mut found: Vec<DatabaseField> = fields
        .iter(&txn)
        .filter_map(|(id, out)| {
            let Out::YMap(field) = out else { return None };
            let field_type = stored_number(field.get(&txn, "ty")).unwrap_or(0);
            let options_by_type = field
                .get(&txn, "type_option")
                .map_or_else(|| json!({}), |out| json_of(&out, &txn));
            let option = options_by_type
                .get(field_type.to_string())
                .cloned()
                .unwrap_or_else(|| json!({}));
            Some(DatabaseField {
                id: id.to_string(),
                name: text_of(&field, &txn, "name"),
                field_type,
                primary: matches!(
                    field.get(&txn, "is_primary"),
                    Some(Out::Any(Any::Bool(true)))
                ),
                option,
                options_by_type,
            })
        })
        .collect();
    found.sort_by(|a, b| (!a.primary, &a.name, &a.id).cmp(&(!b.primary, &b.name, &b.id)));
    Ok(found)
}

pub fn database_views(doc: &Doc, database_id: &str) -> Result<Vec<DatabaseView>> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let database = database_map(&root, &txn, database_id)?;
    let Some(Out::YMap(views)) = database.get(&txn, "views") else {
        return Ok(Vec::new());
    };
    let mut found: Vec<DatabaseView> = views
        .iter(&txn)
        .filter_map(|(id, out)| {
            let Out::YMap(view) = out else { return None };
            let settings = match view.get(&txn, "field_settings") {
                Some(out) => json_of(&out, &txn),
                None => json!({}),
            };
            let hidden_fields = settings
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, setting)| {
                    setting.get("visibility").and_then(Value::as_f64) == Some(HIDDEN as f64)
                })
                .map(|(field, _)| field.clone())
                .collect();
            Some(DatabaseView {
                id: id.to_string(),
                name: text_of(&view, &txn, "name"),
                layout: stored_number(view.get(&txn, "layout")).unwrap_or(0),
                field_ids: ids_in(&view, &txn, "field_orders"),
                hidden_fields,
                row_ids: ids_in(&view, &txn, "row_orders"),
                filters: items_in(&view, &txn, "filters"),
                sorts: items_in(&view, &txn, "sorts"),
                form_fields: view
                    .get(&txn, "form_field_settings")
                    .map_or(Value::Null, |out| json_of(&out, &txn)),
                groups: items_in(&view, &txn, "groups"),
                layout_settings: view
                    .get(&txn, "layout_settings")
                    .map_or(Value::Null, |out| json_of(&out, &txn)),
                is_inline: matches!(view.get(&txn, "is_inline"), Some(Out::Any(Any::Bool(true)))),
                embedded: matches!(view.get(&txn, "embedded"), Some(Out::Any(Any::Bool(true)))),
                calculations: items_in(&view, &txn, "calculations"),
                field_settings: settings,
            })
        })
        .collect();
    found.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    Ok(found)
}

pub(crate) struct ViewParts {
    pub orders: Option<ArrayRef>,
    pub settings: Option<MapRef>,
}

fn parts_of_views(
    database: &MapRef,
    txn: &impl ReadTxn,
    database_id: &str,
) -> Result<Vec<ViewParts>> {
    Ok(crate::collab_edit::view_maps(database, txn, database_id)?
        .iter()
        .map(|view| ViewParts {
            orders: match view.get(txn, "field_orders") {
                Some(Out::YArray(orders)) => Some(orders),
                _ => None,
            },
            settings: match view.get(txn, "field_settings") {
                Some(Out::YMap(settings)) => Some(settings),
                _ => None,
            },
        })
        .collect())
}

fn entries(option: &Value) -> Result<Vec<(String, In)>> {
    option
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| Ok((key.clone(), value_to_in(value)?)))
        .collect()
}

fn unused_field_id(fields: &MapRef, txn: &impl ReadTxn) -> String {
    let mut id = new_short_id();
    while fields.contains_key(txn, &id) {
        id = new_short_id();
    }
    id
}

pub fn add_database_field(
    doc: &Doc,
    database_id: &str,
    name: &str,
    field_type: i64,
    option: &Value,
) -> Result<String> {
    let root = doc.get_or_insert_map("data");
    let fields;
    let views;
    let id;
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        fields = expect_map(
            database.get(&txn, "fields").ok_or_else(|| {
                Error::Other(format!(
                    "Database collab {database_id} has no database/fields map."
                ))
            })?,
            "database/fields",
        )?;
        views = parts_of_views(&database, &txn, database_id)?;
        id = unused_field_id(&fields, &txn);
    }
    let option = entries(option)?;
    let now = now_unix().to_string();

    let mut txn = doc.transact_mut();
    let field = fields.insert(&mut txn, id.as_str(), MapPrelim::default());
    field.insert(&mut txn, "name", name);
    field.insert(&mut txn, "id", id.as_str());
    field.insert(&mut txn, "ty", In::from(Any::from(field_type)));
    field.insert(&mut txn, "created_at", now.as_str());
    field.insert(&mut txn, "last_modified", now.as_str());
    field.insert(&mut txn, "is_primary", false);
    field.insert(&mut txn, "icon", "");
    let options = field.insert(&mut txn, "type_option", MapPrelim::default());
    let stored = options.insert(&mut txn, field_type.to_string(), MapPrelim::default());
    for (key, value) in option {
        stored.insert(&mut txn, key, value);
    }
    for view in &views {
        if let Some(settings) = &view.settings {
            let setting = settings.insert(&mut txn, id.as_str(), MapPrelim::default());
            setting.insert(&mut txn, "visibility", In::from(Any::from(SHOWN)));
            setting.insert(&mut txn, "wrap", false);
        }
        if let Some(orders) = &view.orders {
            orders.push_back(&mut txn, field_order(&id)?);
        }
    }
    txn.commit();
    Ok(id)
}

fn field_order(id: &str) -> Result<In> {
    value_to_in(&json!({"id": id}))
}

fn type_options_of(
    field: &MapRef,
    txn: &impl ReadTxn,
    field_id: &str,
    field_type: i64,
) -> Result<(Option<MapRef>, Option<MapRef>)> {
    let what = format!("The type option of field {field_id}");
    let options = match field.get(txn, "type_option") {
        Some(Out::YMap(options)) => options,
        None => return Ok((None, None)),
        Some(_) => return Err(not_as_expected(&what)),
    };
    let option = match options.get(txn, &field_type.to_string()) {
        Some(Out::YMap(option)) => Some(option),
        None => None,
        Some(_) => return Err(not_as_expected(&what)),
    };
    Ok((Some(options), option))
}

pub struct TypeOptionChange<'a> {
    pub field_type: i64,
    pub set: &'a Value,
    pub remove: &'a [&'a str],
    pub becomes_the_type: bool,
}

pub fn change_type_option(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    change: &TypeOptionChange,
) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let field;
    let options;
    let option;
    let stamp;
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        field = field_of_database(&database, &txn, database_id, field_id)?.1;
        for key in ["ty", "last_modified"] {
            if let Some(value) = field.get(&txn, key) {
                let what = format!("The {key} entry of field {field_id}");
                refuse_nested_value(&value, &txn, &what)?;
            }
        }
        (options, option) = type_options_of(&field, &txn, field_id, change.field_type)?;
        if let Some(option) = &option {
            let touched = change
                .set
                .as_object()
                .into_iter()
                .flatten()
                .map(|(key, _)| key.as_str())
                .chain(change.remove.iter().copied());
            for key in touched {
                if let Some(value) = option.get(&txn, key) {
                    let what = format!("The {key} setting of field {field_id}");
                    refuse_nested_value(&value, &txn, &what)?;
                }
            }
        }
        stamp = Stamp::like(field.get(&txn, "last_modified").as_ref());
    }
    let set = entries(change.set)?;

    let mut txn = doc.transact_mut();
    let options = match options {
        Some(options) => options,
        None => field.insert(&mut txn, "type_option", MapPrelim::default()),
    };
    let option = match option {
        Some(option) => option,
        None => options.insert(
            &mut txn,
            change.field_type.to_string(),
            MapPrelim::default(),
        ),
    };
    for (key, value) in set {
        option.insert(&mut txn, key, value);
    }
    for key in change.remove {
        option.remove(&mut txn, key);
    }
    if change.becomes_the_type {
        field.insert(&mut txn, "ty", In::from(Any::from(change.field_type)));
    }
    field.insert(&mut txn, "last_modified", In::from(stamp.any()));
    txn.commit();
    Ok(())
}

pub fn set_field_visibility(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    view_ids: &[String],
    visibility: i64,
) -> Result<usize> {
    set_field_setting(
        doc,
        database_id,
        field_id,
        view_ids,
        "visibility",
        &Any::from(visibility),
    )
}

fn is_the_same_setting(stored: Option<Out>, key: &str, wanted: &Any) -> bool {
    let stored = match stored {
        Some(Out::Any(any)) => any,
        None => match key {
            "visibility" => Any::from(SHOWN),
            "wrap" => Any::Bool(false),
            "width" => Any::from(DEFAULT_WIDTH),
            _ => return false,
        },
        Some(_) => return false,
    };
    match (setting_number(&stored), setting_number(wanted)) {
        (Some(stored), Some(wanted)) => stored == wanted,
        _ => &stored == wanted,
    }
}

pub fn setting_number(any: &Any) -> Option<f64> {
    match any {
        Any::Number(Number::Float(number)) => Some(*number),
        Any::Number(Number::Int(number)) => Some(*number as f64),
        Any::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub fn set_field_setting(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    view_ids: &[String],
    key: &str,
    value: &Any,
) -> Result<usize> {
    let root = doc.get_or_insert_map("data");
    let mut places: Vec<(MapRef, Option<MapRef>, Option<MapRef>)> = Vec::new();
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        field_of_database(&database, &txn, database_id, field_id)?;
        let views = expect_map(
            database
                .get(&txn, "views")
                .ok_or_else(|| not_as_expected("The list of views"))?,
            "database/views",
        )?;
        for view_id in view_ids {
            let Some(Out::YMap(view)) = views.get(&txn, view_id) else {
                return Err(Error::Validation(format!(
                    "Database {database_id} has no view {view_id}."
                )));
            };
            let what = format!("The settings of field {field_id} in view {view_id}");
            let settings = match view.get(&txn, "field_settings") {
                Some(Out::YMap(settings)) => Some(settings),
                None => None,
                Some(_) => return Err(not_as_expected(&what)),
            };
            let setting = match settings.as_ref().and_then(|all| all.get(&txn, field_id)) {
                Some(Out::YMap(setting)) => Some(setting),
                None => None,
                Some(_) => return Err(not_as_expected(&what)),
            };
            places.push((view, settings, setting));
        }
    }
    let mut txn = doc.transact_mut();
    let mut changed = 0;
    for (view, settings, setting) in places {
        let settings = match settings {
            Some(settings) => settings,
            None => view.insert(&mut txn, "field_settings", MapPrelim::default()),
        };
        let setting = match setting {
            Some(setting) => setting,
            None => {
                let setting = settings.insert(&mut txn, field_id, MapPrelim::default());
                setting.insert(&mut txn, "wrap", false);
                setting
            }
        };
        if !is_the_same_setting(setting.get(&txn, key), key, value) {
            changed += 1;
        }
        setting.insert(&mut txn, key, In::from(value.clone()));
    }
    txn.commit();
    Ok(changed)
}

fn view_of_database(
    database: &MapRef,
    txn: &impl ReadTxn,
    database_id: &str,
    view_id: &str,
) -> Result<MapRef> {
    let views = expect_map(
        database
            .get(txn, "views")
            .ok_or_else(|| not_as_expected("The list of views"))?,
        "database/views",
    )?;
    match views.get(txn, view_id) {
        Some(Out::YMap(view)) => Ok(view),
        _ => Err(Error::Validation(format!(
            "Database {database_id} has no view {view_id}."
        ))),
    }
}

pub fn place_field(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    field_id: &str,
    spot: &Spot,
) -> Result<bool> {
    if field_id == spot.anchor() {
        return Err(Error::Validation(format!(
            "Field {field_id} cannot go before or after itself."
        )));
    }
    let root = doc.get_or_insert_map("data");
    let (orders, from, anchor) = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        let view = view_of_database(&database, &txn, database_id, view_id)?;
        let Some(Out::YArray(orders)) = view.get(&txn, "field_orders") else {
            return Err(not_as_expected(&format!(
                "The order of the fields of view {view_id}"
            )));
        };
        let index = |id: &str| {
            shown_index(&orders, &txn, id)
                .ok_or_else(|| Error::Validation(format!("Field {id} is not in view {view_id}.")))
        };
        let from = index(field_id)?;
        let anchor = index(spot.anchor())?;
        (orders.clone(), from, anchor)
    };
    let before = {
        let txn = doc.transact();
        ids_of_order(&orders, &txn)
    };
    let mut txn = doc.transact_mut();
    move_entry(&orders, &mut txn, from, anchor, spot);
    let after = ids_of_order(&orders, &txn);
    txn.commit();
    Ok(before != after)
}

fn ids_of_order(orders: &ArrayRef, txn: &impl ReadTxn) -> Vec<String> {
    orders
        .iter(txn)
        .filter_map(|out| Some(json_of(&out, txn).get("id")?.as_str()?.to_string()))
        .collect()
}

pub fn set_calculation(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    field_id: &str,
    calculation: Option<(i64, Any)>,
) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let (view, list, found) = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        field_of_database(&database, &txn, database_id, field_id)?;
        let view = view_of_database(&database, &txn, database_id, view_id)?;
        let list = match view.get(&txn, "calculations") {
            Some(Out::YArray(list)) => Some(list),
            None => None,
            Some(_) => {
                return Err(not_as_expected(&format!(
                    "The calculations of view {view_id}"
                )))
            }
        };
        let found = list.as_ref().and_then(|list| {
            list.iter(&txn).position(|out| {
                json_of(&out, &txn).get("field_id").and_then(Value::as_str) == Some(field_id)
            })
        });
        (view, list, found.map(|index| index as u32))
    };
    let mut txn = doc.transact_mut();
    let Some((kind, value)) = calculation else {
        if let (Some(list), Some(index)) = (list, found) {
            list.remove(&mut txn, index);
        }
        txn.commit();
        return Ok(());
    };
    let list = match list {
        Some(list) => list,
        None => view.insert(&mut txn, "calculations", ArrayPrelim::default()),
    };
    let stored = found.and_then(|index| list.get(&txn, index));
    if let Some(Out::YMap(entry)) = &stored {
        entry.insert(&mut txn, "ty", Any::from(kind as f64));
        entry.insert(&mut txn, "calculation_value", value);
        txn.commit();
        return Ok(());
    }
    let kept_id = stored.and_then(|out| {
        json_of(&out, &txn)
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    let index = match found {
        Some(index) => {
            list.remove(&mut txn, index);
            index
        }
        None => list.len(&txn),
    };
    let entry = MapPrelim::from_iter([
        (
            "id".to_string(),
            In::from(kept_id.unwrap_or_else(new_short_id)),
        ),
        ("field_id".to_string(), In::from(field_id)),
        ("ty".to_string(), In::from(Any::from(kind as f64))),
        ("calculation_value".to_string(), In::from(value)),
    ]);
    list.insert(&mut txn, index, entry);
    txn.commit();
    Ok(())
}

pub fn duplicate_database_field(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    new_name: &str,
) -> Result<String> {
    let root = doc.get_or_insert_map("data");
    let fields;
    let id;
    let field_type;
    let mut type_options: Vec<(String, Vec<(String, In)>)> = Vec::new();
    let mut other_entries: Vec<(String, In)> = Vec::new();
    let mut places: Vec<(ViewParts, Option<u32>, JsonMap<String, Value>)> = Vec::new();
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        let field;
        (fields, field) = field_of_database(&database, &txn, database_id, field_id)?;
        refuse_deep_field(&field, &txn, field_id)?;
        id = unused_field_id(&fields, &txn);
        field_type = stored_number(field.get(&txn, "ty")).unwrap_or(0);
        let Value::Object(stored) = json_of(&Out::YMap(field), &txn) else {
            return Err(not_as_expected(&format!("Field {field_id}")));
        };
        for (key, value) in &stored {
            match (key.as_str(), value) {
                ("type_option", Value::Object(options)) => {
                    for (type_key, option) in options {
                        let option = without_reciprocal(type_key, option);
                        type_options.push((type_key.clone(), entries(&option)?));
                    }
                }
                ("id" | "name" | "is_primary" | "created_at" | "last_modified", _) => {}
                _ => other_entries.push((key.clone(), value_to_in(value)?)),
            }
        }
        for view in parts_of_views(&database, &txn, database_id)? {
            let at = match &view.orders {
                Some(orders) => {
                    let what = format!("A field order of field {field_id}");
                    entries_of_field(orders, &txn, "id", field_id, &what)?
                        .first()
                        .copied()
                }
                None => None,
            };
            let setting = view
                .settings
                .as_ref()
                .and_then(|settings| settings.get(&txn, field_id))
                .map(|setting| json_of(&setting, &txn));
            let setting = match setting {
                Some(Value::Object(setting)) => setting,
                _ => JsonMap::new(),
            };
            places.push((view, at, setting));
        }
    }
    let now = now_unix().to_string();

    let mut txn = doc.transact_mut();
    let field = fields.insert(&mut txn, id.as_str(), MapPrelim::default());
    field.insert(&mut txn, "id", id.as_str());
    field.insert(&mut txn, "name", new_name);
    field.insert(&mut txn, "is_primary", false);
    field.insert(&mut txn, "created_at", now.as_str());
    field.insert(&mut txn, "last_modified", now.as_str());
    for (key, value) in other_entries {
        field.insert(&mut txn, key, value);
    }
    field.insert(&mut txn, "ty", In::from(Any::from(field_type)));
    let options = field.insert(&mut txn, "type_option", MapPrelim::default());
    for (type_key, option) in type_options {
        let stored = options.insert(&mut txn, type_key, MapPrelim::default());
        for (key, value) in option {
            stored.insert(&mut txn, key, value);
        }
    }
    for (view, at, setting) in places {
        if let Some(settings) = &view.settings {
            let copy = settings.insert(&mut txn, id.as_str(), MapPrelim::default());
            for (key, value) in &setting {
                copy.insert(&mut txn, key.as_str(), value_to_in(value)?);
            }
            if setting.is_empty() {
                copy.insert(&mut txn, "visibility", In::from(Any::from(SHOWN)));
            }
        }
        if let Some(orders) = &view.orders {
            let at = at.map_or(orders.len(&txn), |at| at + 1);
            orders.insert(&mut txn, at, field_order(&id)?);
        }
    }
    txn.commit();
    Ok(id)
}

fn without_reciprocal(type_key: &str, option: &Value) -> Value {
    let mut option = option.clone();
    if type_key == FIELD_TYPE_RELATION.to_string() {
        if let Some(entries) = option.as_object_mut() {
            for key in RECIPROCAL_ENTRIES {
                entries.remove(key);
            }
            entries.insert("is_two_way".into(), json!(false));
        }
    }
    option
}

pub fn row_map(doc: &Doc, row_id: &str) -> Result<MapRef> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    match root.get(&txn, "data") {
        Some(Out::YMap(row)) => Ok(row),
        _ => Err(Error::Validation(format!(
            "Database row {row_id} has no row data in its collab."
        ))),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum NewCell {
    Entries(JsonMap<String, Value>),
    List(Vec<String>),
    CopyOf(String),
    Gone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CellChange {
    pub field_id: String,
    pub field_type: i64,
    pub cell: NewCell,
}

enum Planned {
    Entries(Vec<(String, In)>),
    List(Vec<String>),
    Gone,
}

fn planned(
    cells: &MapRef,
    txn: &impl ReadTxn,
    change: &CellChange,
    row_id: &str,
) -> Result<Option<(i64, Planned)>> {
    Ok(Some(match &change.cell {
        NewCell::Gone => (change.field_type, Planned::Gone),
        NewCell::List(items) => (change.field_type, Planned::List(items.clone())),
        NewCell::Entries(entries) => (
            change.field_type,
            Planned::Entries(
                entries
                    .iter()
                    .map(|(key, value)| Ok((key.clone(), value_to_in(value)?)))
                    .collect::<Result<_>>()?,
            ),
        ),
        NewCell::CopyOf(source) => {
            let Some(Out::YMap(cell)) = cells.get(txn, source) else {
                return Ok(None);
            };
            let field_type =
                stored_number(cell.get(txn, "field_type")).unwrap_or(change.field_type);
            if let Some(Out::YArray(list)) = cell.get(txn, "data") {
                let items = list
                    .iter(txn)
                    .map(|out| match json_of(&out, txn) {
                        Value::String(text) => Ok(text),
                        _ => Err(not_as_expected(&format!(
                            "The cell of field {source} in row {row_id}"
                        ))),
                    })
                    .collect::<Result<_>>()?;
                return Ok(Some((field_type, Planned::List(items))));
            }
            let mut copied = Vec::new();
            for (key, out) in cell.iter(txn) {
                let what = format!("The {key} entry of field {source} in row {row_id}");
                refuse_nested_value(&out, txn, &what)?;
                if !["field_type", "created_at", "last_modified"].contains(&key) {
                    copied.push((key.to_string(), value_to_in(&json_of(&out, txn))?));
                }
            }
            (field_type, Planned::Entries(copied))
        }
    }))
}

pub fn change_row_cells(
    doc: &Doc,
    database_id: &str,
    row_id: &str,
    changes: &[CellChange],
) -> Result<usize> {
    let row = row_map(doc, row_id)?;
    let cells;
    let stamp;
    let mut plans = Vec::new();
    {
        let txn = doc.transact();
        let owner = text_of(&row, &txn, "database_id");
        if !owner.is_empty() && owner != database_id {
            return Err(Error::Validation(format!(
                "Database row {row_id} belongs to database {owner}."
            )));
        }
        cells = match row.get(&txn, "cells") {
            Some(Out::YMap(cells)) => cells,
            _ => {
                return Err(not_as_expected(&format!("The cells of row {row_id}")));
            }
        };
        for change in changes {
            let before = cells.get(&txn, &change.field_id);
            if before
                .as_ref()
                .is_some_and(|out| !matches!(out, Out::YMap(_)))
            {
                return Err(not_as_expected(&format!(
                    "The cell of field {} in row {row_id}",
                    change.field_id
                )));
            }
            if let Some(Out::YMap(cell)) = &before {
                for (key, out) in cell.iter(&txn) {
                    if key == "data" && matches!(out, Out::YArray(_)) {
                        continue;
                    }
                    let what = format!(
                        "The {key} entry of field {} in row {row_id}",
                        change.field_id
                    );
                    refuse_nested_value(&out, &txn, &what)?;
                }
            }
            if let Some((field_type, plan)) = planned(&cells, &txn, change, row_id)? {
                if matches!(plan, Planned::Gone) && before.is_none() {
                    continue;
                }
                plans.push((change.field_id.as_str(), field_type, plan, before));
            }
        }
        stamp = Stamp::like(row.get(&txn, "last_modified").as_ref());
    }
    if plans.is_empty() {
        return Ok(0);
    }
    let count = plans.len();

    let mut txn = doc.transact_mut();
    for (field_id, field_type, plan, before) in plans {
        if matches!(plan, Planned::Gone) {
            cells.remove(&mut txn, field_id);
            continue;
        }
        let cell = match before {
            Some(Out::YMap(cell)) => cell,
            _ => {
                let cell = cells.insert(&mut txn, field_id, MapPrelim::default());
                cell.insert(&mut txn, "created_at", In::from(stamp.any()));
                cell
            }
        };
        match plan {
            Planned::Entries(entries) => {
                let kept = ["created_at", "data"];
                let old: Vec<String> = cell
                    .keys(&txn)
                    .filter(|key| !kept.contains(key) && !entries.iter().any(|(k, _)| k == key))
                    .map(str::to_string)
                    .collect();
                for key in old {
                    cell.remove(&mut txn, &key);
                }
                for (key, value) in entries {
                    cell.insert(&mut txn, key, value);
                }
            }
            Planned::List(items) => {
                let items: Vec<In> = items.into_iter().map(In::from).collect();
                cell.insert(&mut txn, "data", yrs::ArrayPrelim::from(items));
                cell.remove(&mut txn, "source_field_type");
            }
            Planned::Gone => {}
        }
        cell.insert(&mut txn, "field_type", In::from(Any::from(field_type)));
        cell.insert(&mut txn, "last_modified", In::from(stamp.any()));
    }
    row.insert(&mut txn, "last_modified", In::from(stamp.any()));
    txn.commit();
    Ok(count)
}

pub fn row_json(doc: &Doc, row_id: &str) -> Result<Value> {
    let row = row_map(doc, row_id)?;
    let txn = doc.transact();
    Ok(json_of(&Out::YMap(row), &txn))
}
