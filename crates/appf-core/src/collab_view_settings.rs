use std::collections::HashMap;

use serde_json::Value;
use yrs::{Any, Array, Doc, Map, MapRef, Out, Transact, TransactionMut};

use crate::collab_edit::{
    database_map, field_of_database, not_as_expected, stored_number, FIELD_TYPE_MULTI_SELECT,
    FIELD_TYPE_SINGLE_SELECT,
};
use crate::collab_views::{
    layout_settings, list_of, stamp_view, view_of_database, view_with_layout, END_FIELD,
    LAYOUT_BOARD, LAYOUT_CALENDAR, LAYOUT_TIMELINE, START_FIELD,
};
use crate::error::{Error, Result};

pub const LAYOUT_GRID: i64 = 0;
pub const LAYOUT_LIST: i64 = 4;
pub const LAYOUT_GALLERY: i64 = 5;
pub const LAYOUT_FEED: i64 = 6;

pub fn number(value: i64) -> Any {
    Any::from(value as f64)
}

pub fn plain_map(entries: &[(&str, Any)]) -> Any {
    let map: HashMap<String, Any> = entries
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.clone()))
        .collect();
    Any::from(map)
}

fn first_settings(layout: i64, date_field: Option<&str>) -> Vec<(&'static str, Any)> {
    let field = || Any::from(date_field.unwrap_or_default());
    match layout {
        LAYOUT_BOARD => vec![
            ("hide_ungrouped_column", Any::Bool(false)),
            ("hide_empty_groups", Any::Bool(false)),
            ("collapse_hidden_groups", Any::Bool(true)),
        ],
        LAYOUT_CALENDAR => vec![
            (START_FIELD, field()),
            ("layout_ty", number(0)),
            ("show_week_numbers", Any::Bool(true)),
            ("show_weekends", Any::Bool(true)),
        ],
        LAYOUT_TIMELINE => vec![
            (START_FIELD, field()),
            ("layout_ty", number(4)),
            ("show_table", Any::Bool(true)),
        ],
        LAYOUT_LIST => vec![
            ("display_mode", number(1)),
            ("visible_field_ids", Any::Array(Vec::new().into())),
            ("show_cover", Any::Bool(true)),
            ("show_icon", Any::Bool(true)),
            ("card_width", number(0)),
            ("show_field_names", Any::Bool(true)),
        ],
        LAYOUT_GALLERY => vec![
            ("show_cover", Any::Bool(true)),
            ("fit_image", Any::Bool(false)),
            ("card_size", number(1)),
            ("card_width", number(0)),
            ("card_preview", number(0)),
        ],
        _ => Vec::new(),
    }
}

fn clear_groups(txn: &mut TransactionMut, view: &MapRef) -> Result<()> {
    if let Some(groups) = list_of(view, txn, "groups")? {
        let count = groups.len(txn);
        groups.remove_range(txn, 0, count);
    }
    Ok(())
}

fn keeps_groups(from: i64, to: i64) -> bool {
    let board_to_plain = from == LAYOUT_BOARD && matches!(to, LAYOUT_GRID | LAYOUT_FEED);
    let list_to_other = from == LAYOUT_LIST && !matches!(to, LAYOUT_LIST | LAYOUT_BOARD);
    to != LAYOUT_LIST && !board_to_plain && !list_to_other
}

fn set_up_layout(
    txn: &mut TransactionMut,
    view: &MapRef,
    layout: i64,
    date_field: Option<&str>,
) -> Result<()> {
    let key = layout.to_string();
    let existed = match view.get(txn, "layout_settings") {
        Some(Out::YMap(all)) => all.get(txn, &key).is_some(),
        _ => false,
    };
    let settings = layout_settings(txn, view, layout)?;
    let fills_each_key = matches!(layout, LAYOUT_LIST | LAYOUT_GALLERY);
    for (key, value) in first_settings(layout, date_field) {
        if (fills_each_key || !existed) && settings.get(txn, key).is_none() {
            settings.insert(txn, key, value);
        }
    }
    if let Some(field) = date_field {
        settings.insert(txn, START_FIELD, field);
        let end = settings.get(txn, END_FIELD);
        if matches!(end, Some(Out::Any(Any::String(ref id))) if id.as_ref() == field) {
            settings.remove(txn, END_FIELD);
        }
    }
    Ok(())
}

pub fn change_layout(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    layout: i64,
    date_field: Option<&str>,
) -> Result<bool> {
    let needs_dates = matches!(layout, LAYOUT_CALENDAR | LAYOUT_TIMELINE);
    let root = doc.get_or_insert_map("data");
    let view = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        view_of_database(&database, &txn, database_id, view_id)?
    };
    let mut txn = doc.transact_mut();
    let current = stored_number(view.get(&txn, "layout")).unwrap_or(LAYOUT_GRID);
    if current == layout {
        return Ok(false);
    }
    if needs_dates && date_field.is_none() {
        return Err(Error::Validation(
            "A calendar or a timeline needs a date field.".into(),
        ));
    }
    if !keeps_groups(current, layout) {
        clear_groups(&mut txn, &view)?;
    }
    if !first_settings(layout, None).is_empty() {
        set_up_layout(&mut txn, &view, layout, date_field.filter(|_| needs_dates))?;
    }
    view.insert(&mut txn, "layout", number(layout));
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(true)
}

pub fn change_layout_settings(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    layout: i64,
    changes: &[(&str, Option<Any>)],
) -> Result<()> {
    let (_, view) = view_with_layout(doc, database_id, view_id, &[layout], "of this layout")?;
    let mut txn = doc.transact_mut();
    let settings = layout_settings(&mut txn, &view, layout)?;
    for (key, value) in changes {
        match value {
            Some(value) => {
                settings.insert(&mut txn, *key, value.clone());
            }
            None => {
                settings.remove(&mut txn, key);
            }
        }
    }
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(())
}

fn option_list(field: &MapRef, txn: &impl yrs::ReadTxn, field_id: &str) -> Result<(MapRef, Value)> {
    let field_type = stored_number(field.get(txn, "ty")).unwrap_or(-1);
    if !matches!(
        field_type,
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT
    ) {
        return Err(Error::Validation(format!(
            "Field {field_id} is not a select or multi select field, so it has no options."
        )));
    }
    let what = format!("The option list of field {field_id}");
    let Some(Out::YMap(type_options)) = field.get(txn, "type_option") else {
        return Err(not_as_expected(&what));
    };
    let Some(Out::YMap(options)) = type_options.get(txn, &field_type.to_string()) else {
        return Err(not_as_expected(&what));
    };
    let content = match options.get(txn, "content") {
        Some(Out::Any(Any::String(raw))) => serde_json::from_str::<Value>(&raw)
            .ok()
            .filter(|content| content.get("options").is_some_and(Value::is_array))
            .ok_or_else(|| not_as_expected(&what))?,
        _ => return Err(not_as_expected(&what)),
    };
    Ok((options, content))
}

pub fn set_option_color(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    option_id: &str,
    color: &str,
) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let (options, mut content) = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        let (_, field) = field_of_database(&database, &txn, database_id, field_id)?;
        option_list(&field, &txn, field_id)?
    };
    let option = content["options"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .find(|option| option.get("id").and_then(Value::as_str) == Some(option_id))
        .ok_or_else(|| Error::Validation(format!("Field {field_id} has no option {option_id}.")))?;
    option["color"] = Value::from(color);
    let mut txn = doc.transact_mut();
    options.insert(&mut txn, "content", content.to_string());
    txn.commit();
    Ok(())
}

pub fn clear_view_groups(doc: &Doc, database_id: &str, view_id: &str) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let view = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        view_of_database(&database, &txn, database_id, view_id)?
    };
    let mut txn = doc.transact_mut();
    clear_groups(&mut txn, &view)?;
    txn.commit();
    Ok(())
}
