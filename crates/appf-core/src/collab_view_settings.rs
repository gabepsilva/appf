use std::collections::HashMap;

use serde_json::Value;
use yrs::types::ToJson;
use yrs::{
    Any, Array, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, Transact, TransactionMut,
};

use crate::collab_edit::{
    database_map, field_of_database, not_as_expected, stored_number, value_to_in, view_maps,
    FIELD_TYPE_MULTI_SELECT, FIELD_TYPE_SINGLE_SELECT,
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

fn change_option(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    option_id: &str,
    change: impl FnOnce(&mut Value),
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
    change(option);
    let mut txn = doc.transact_mut();
    options.insert(&mut txn, "content", content.to_string());
    txn.commit();
    Ok(())
}

pub fn set_option_color(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    option_id: &str,
    color: &str,
) -> Result<()> {
    change_option(doc, database_id, field_id, option_id, |option| {
        option["color"] = Value::from(color);
    })
}

pub fn rename_option(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    option_id: &str,
    name: &str,
) -> Result<()> {
    change_option(doc, database_id, field_id, option_id, |option| {
        option["name"] = Value::from(name);
    })
}

pub fn without_option(content: &str, option_id: &str) -> Option<String> {
    without_options(content, &[option_id.to_string()])
}

pub fn without_options(content: &str, option_ids: &[String]) -> Option<String> {
    let ids: Vec<&str> = content
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    let named = |id: &str| option_ids.iter().any(|gone| gone == id);
    ids.iter().any(|id| named(id)).then(|| {
        ids.into_iter()
            .filter(|id| !named(id))
            .collect::<Vec<_>>()
            .join(",")
    })
}

fn filters_naming_options(
    list: &ArrayRef,
    txn: &impl ReadTxn,
    field_id: &str,
    option_ids: &[String],
    found: &mut Vec<(MapRef, String)>,
) {
    for out in list.iter(txn) {
        let Out::YMap(filter) = out else { continue };
        if let Some(Out::YArray(children)) = filter.get(txn, "children") {
            filters_naming_options(&children, txn, field_id, option_ids, found);
        }
        let of_field = matches!(filter.get(txn, "field_id"), Some(Out::Any(Any::String(id))) if &*id == field_id);
        if let (true, Some(Out::Any(Any::String(content)))) = (of_field, filter.get(txn, "content"))
        {
            if let Some(rest) = without_options(&content, option_ids) {
                found.push((filter.clone(), rest));
            }
        }
    }
}

fn column_lists_of_field(view: &MapRef, txn: &impl ReadTxn, field_id: &str) -> Vec<ArrayRef> {
    let Ok(Some(settings)) = list_of(view, txn, "groups") else {
        return Vec::new();
    };
    settings
        .iter(txn)
        .filter_map(|setting| {
            let Out::YMap(setting) = setting else {
                return None;
            };
            let of_field = matches!(setting.get(txn, "field_id"), Some(Out::Any(Any::String(id))) if &*id == field_id);
            match setting.get(txn, "groups") {
                Some(Out::YArray(columns)) if of_field => Some(columns),
                _ => None,
            }
        })
        .collect()
}

fn column_values(columns: &ArrayRef, txn: &impl ReadTxn) -> Vec<Value> {
    columns
        .iter(txn)
        .map(|column| serde_json::to_value(column.to_json(txn)).unwrap_or(Value::Null))
        .collect()
}

fn column_id(column: &Value) -> &str {
    column.get("id").and_then(Value::as_str).unwrap_or_default()
}

fn columns_of_options(
    view: &MapRef,
    txn: &impl ReadTxn,
    field_id: &str,
    option_ids: &[String],
) -> Vec<(ArrayRef, Vec<u32>)> {
    column_lists_of_field(view, txn, field_id)
        .into_iter()
        .filter_map(|columns| {
            let mut at: Vec<u32> = column_values(&columns, txn)
                .iter()
                .zip(0u32..)
                .filter(|(column, _)| option_ids.iter().any(|id| id == column_id(column)))
                .map(|(_, index)| index)
                .collect();
            at.sort_unstable_by(|a, b| b.cmp(a));
            (!at.is_empty()).then_some((columns, at))
        })
        .collect()
}

fn option_ids_of(content: &Value) -> Vec<String> {
    content["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|option| column_id(option).to_string())
        .collect()
}

pub fn delete_option(doc: &Doc, database_id: &str, field_id: &str, option_id: &str) -> Result<()> {
    delete_options(doc, database_id, field_id, &[option_id.to_string()])
}

pub fn delete_options(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    option_ids: &[String],
) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let (options, mut content, views) = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        let (_, field) = field_of_database(&database, &txn, database_id, field_id)?;
        let (options, content) = option_list(&field, &txn, field_id)?;
        (options, content, view_maps(&database, &txn, database_id)?)
    };
    let known = option_ids_of(&content);
    if let Some(missing) = option_ids.iter().find(|id| !known.contains(id)) {
        return Err(Error::Validation(format!(
            "Field {field_id} has no option {missing}."
        )));
    }
    if let Some(list) = content["options"].as_array_mut() {
        list.retain(|option| !option_ids.iter().any(|id| id == column_id(option)));
    }
    let (columns, filters) = {
        let txn = doc.transact();
        let mut columns = Vec::new();
        let mut filters = Vec::new();
        for view in &views {
            columns.push((
                view.clone(),
                columns_of_options(view, &txn, field_id, option_ids),
            ));
            if let Ok(Some(list)) = list_of(view, &txn, "filters") {
                filters_naming_options(&list, &txn, field_id, option_ids, &mut filters);
            }
        }
        (columns, filters)
    };
    let mut txn = doc.transact_mut();
    options.insert(&mut txn, "content", content.to_string());
    for (view, found) in columns {
        if found.is_empty() {
            continue;
        }
        for (list, indexes) in found {
            for index in indexes {
                list.remove(&mut txn, index);
            }
        }
        stamp_view(&mut txn, &view);
    }
    for (filter, rest) in filters {
        filter.insert(&mut txn, "content", rest);
    }
    txn.commit();
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionPlace {
    First,
    Last,
    Before(String),
    After(String),
}

pub fn moved_in_list(
    ids: &[String],
    moving: &str,
    place: &OptionPlace,
    is_an_option: impl Fn(&str) -> bool,
) -> Option<(usize, usize)> {
    let from = ids.iter().position(|id| id == moving)?;
    let rest: Vec<&String> = ids.iter().filter(|id| *id != moving).collect();
    let to = match place {
        OptionPlace::First => rest.iter().position(|id| is_an_option(id)).unwrap_or(from),
        OptionPlace::Last => rest
            .iter()
            .rposition(|id| is_an_option(id))
            .map_or(from, |at| at + 1),
        OptionPlace::Before(anchor) => rest.iter().position(|id| *id == anchor)?,
        OptionPlace::After(anchor) => rest.iter().position(|id| *id == anchor)? + 1,
    };
    Some((from, to))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct OptionMoved {
    pub option_moved: bool,
    pub board_columns: usize,
}

fn column_prelim(column: &Value) -> Result<MapPrelim> {
    let entries = column
        .as_object()
        .ok_or_else(|| not_as_expected("A column of a board"))?
        .iter()
        .map(|(key, value)| Ok((key.clone(), value_to_in(value)?)))
        .collect::<Result<Vec<(String, In)>>>()?;
    Ok(MapPrelim::from_iter(entries))
}

pub fn move_option(
    doc: &Doc,
    database_id: &str,
    field_id: &str,
    option_id: &str,
    place: &OptionPlace,
) -> Result<OptionMoved> {
    let root = doc.get_or_insert_map("data");
    let (options, mut content, views) = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        let (_, field) = field_of_database(&database, &txn, database_id, field_id)?;
        let (options, content) = option_list(&field, &txn, field_id)?;
        (options, content, view_maps(&database, &txn, database_id)?)
    };
    let ids = option_ids_of(&content);
    let anchor = match place {
        OptionPlace::Before(anchor) | OptionPlace::After(anchor) => Some(anchor),
        _ => None,
    };
    if let Some(anchor) = anchor {
        if anchor == option_id {
            return Err(Error::Validation(
                "An option cannot be placed next to itself; name another option.".into(),
            ));
        }
        if !ids.contains(anchor) {
            return Err(Error::Validation(format!(
                "Field {field_id} has no option {anchor}."
            )));
        }
    }
    let (from, to) = moved_in_list(&ids, option_id, place, |_| true)
        .ok_or_else(|| Error::Validation(format!("Field {field_id} has no option {option_id}.")))?;
    if let Some(list) = content["options"].as_array_mut() {
        let option = list.remove(from);
        list.insert(to, option);
    }
    let is_an_option = |id: &str| ids.iter().any(|known| known == id);
    let mut moves = Vec::new();
    {
        let txn = doc.transact();
        for view in &views {
            for columns in column_lists_of_field(view, &txn, field_id) {
                let values = column_values(&columns, &txn);
                let column_ids: Vec<String> = values
                    .iter()
                    .map(|value| column_id(value).to_string())
                    .collect();
                if let Some((at, goes)) = moved_in_list(&column_ids, option_id, place, is_an_option)
                {
                    if at != goes {
                        moves.push((view.clone(), columns, at, goes, values[at].clone()));
                    }
                }
            }
        }
    }
    let result = OptionMoved {
        option_moved: from != to,
        board_columns: moves.len(),
    };
    if !result.option_moved && moves.is_empty() {
        return Ok(result);
    }
    let mut txn = doc.transact_mut();
    if result.option_moved {
        options.insert(&mut txn, "content", content.to_string());
    }
    for (view, columns, at, goes, column) in moves {
        columns.remove(&mut txn, at as u32);
        columns.insert(&mut txn, goes as u32, column_prelim(&column)?);
        stamp_view(&mut txn, &view);
    }
    txn.commit();
    Ok(result)
}

pub fn move_board_column(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    column: &str,
    place: &OptionPlace,
) -> Result<bool> {
    let (_, view) = view_with_layout(doc, database_id, view_id, &[LAYOUT_BOARD], "a board")?;
    let (columns, values) = {
        let txn = doc.transact();
        let setting = match list_of(&view, &txn, "groups")?.and_then(|list| list.get(&txn, 0)) {
            Some(Out::YMap(setting)) => list_of(&setting, &txn, "groups")?,
            _ => None,
        };
        let columns = setting.ok_or_else(|| {
            Error::Validation(format!("Board {view_id} is not grouped by a field yet."))
        })?;
        let values = column_values(&columns, &txn);
        (columns, values)
    };
    if let OptionPlace::Before(anchor) | OptionPlace::After(anchor) = place {
        if anchor == column {
            return Err(Error::Validation(
                "A column cannot be placed next to itself; name another column.".into(),
            ));
        }
    }
    let ids: Vec<String> = values
        .iter()
        .map(|value| column_id(value).to_string())
        .collect();
    let (from, to) = moved_in_list(&ids, column, place, |_| true).ok_or_else(|| {
        Error::Validation(format!("Board {view_id} does not have the columns named."))
    })?;
    if from == to {
        return Ok(false);
    }
    let moved = column_prelim(&values[from])?;
    let mut txn = doc.transact_mut();
    columns.remove(&mut txn, from as u32);
    columns.insert(&mut txn, to as u32, moved);
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(true)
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
