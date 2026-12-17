use serde_json::{json, Map as JsonMap, Value};
use yrs::types::ToJson;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, Transact,
};

use crate::collab_edit::{
    database_map, expect_map, field_of_database, new_short_id, not_as_expected, stored_number,
    value_to_in,
};
use crate::error::{Error, Result};

pub const LAYOUT_FORM: i64 = 7;
pub const FILTERS_JOINED_BY_AND: i64 = 0;
pub const FILTERS_JOINED_BY_OR: i64 = 1;
pub const FILTER_OF_ONE_FIELD: i64 = 2;

const FORM_DECIDED: &str = "__form_decided__";
const FORM_ORDER_UNSET: f64 = 0xffff_ffff_u32 as f64;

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

fn list_of(view: &MapRef, txn: &impl ReadTxn, key: &str) -> Result<Option<ArrayRef>> {
    match view.get(txn, key) {
        Some(Out::YArray(list)) => Ok(Some(list)),
        None => Ok(None),
        Some(_) => Err(not_as_expected(&format!("The {key} of this view"))),
    }
}

fn json_of(out: &Out, txn: &impl ReadTxn) -> Value {
    serde_json::to_value(out.to_json(txn)).unwrap_or(Value::Null)
}

fn index_in(
    list: &ArrayRef,
    txn: &impl ReadTxn,
    matches: impl Fn(&Value) -> bool,
) -> Option<(u32, Out, Value)> {
    list.iter(txn).zip(0u32..).find_map(|(out, index)| {
        let value = json_of(&out, txn);
        matches(&value).then_some((index, out, value))
    })
}

fn insert_map(
    txn: &mut yrs::TransactionMut,
    list: &ArrayRef,
    entries: &JsonMap<String, Value>,
) -> Result<()> {
    let entries: Vec<(String, In)> = entries
        .iter()
        .map(|(key, value)| Ok((key.clone(), value_to_in(value)?)))
        .collect::<Result<_>>()?;
    let map = list.push_back(txn, MapPrelim::default());
    for (key, value) in entries {
        map.insert(txn, key, value);
    }
    Ok(())
}

pub fn set_sort(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    field_id: &str,
    descending: bool,
) -> Result<String> {
    let root = doc.get_or_insert_map("data");
    let condition = json!(i64::from(descending));
    let view;
    let sorts;
    let current;
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        field_of_database(&database, &txn, database_id, field_id)?;
        view = view_of_database(&database, &txn, database_id, view_id)?;
        sorts = list_of(&view, &txn, "sorts")?;
        current = sorts.as_ref().and_then(|sorts| {
            index_in(sorts, &txn, |sort| {
                sort.get("field_id") == Some(&json!(field_id))
            })
        });
    }
    let mut txn = doc.transact_mut();
    let sorts = match sorts {
        Some(sorts) => sorts,
        None => view.insert(&mut txn, "sorts", ArrayPrelim::default()),
    };
    let id = match current {
        Some((index, out, mut value)) => {
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if let Out::YMap(sort) = out {
                sort.insert(&mut txn, "condition", value_to_in(&condition)?);
            } else {
                if let Some(entries) = value.as_object_mut() {
                    entries.insert("condition".into(), condition);
                }
                sorts.remove(&mut txn, index);
                sorts.insert(&mut txn, index, value_to_in(&value)?);
            }
            id
        }
        None => {
            let id = new_short_id();
            let entries = JsonMap::from_iter([
                ("id".to_string(), json!(id)),
                ("field_id".to_string(), json!(field_id)),
                ("condition".to_string(), condition),
            ]);
            insert_map(&mut txn, &sorts, &entries)?;
            id
        }
    };
    txn.commit();
    Ok(id)
}

pub fn remove_sorts(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    field_id: Option<&str>,
) -> Result<usize> {
    let root = doc.get_or_insert_map("data");
    let sorts;
    let cut: Vec<u32>;
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        let view = view_of_database(&database, &txn, database_id, view_id)?;
        let Some(list) = list_of(&view, &txn, "sorts")? else {
            return Ok(0);
        };
        sorts = list;
        cut = sorts
            .iter(&txn)
            .zip(0u32..)
            .filter(|(out, _)| {
                field_id.is_none_or(|id| json_of(out, &txn).get("field_id") == Some(&json!(id)))
            })
            .map(|(_, index)| index)
            .collect();
    }
    let mut txn = doc.transact_mut();
    for index in cut.iter().rev() {
        sorts.remove(&mut txn, *index);
    }
    txn.commit();
    Ok(cut.len())
}

fn filter_type_of(filter: &Value) -> i64 {
    filter
        .get("filter_type")
        .and_then(Value::as_f64)
        .map_or(FILTER_OF_ONE_FIELD, |kind| kind as i64)
}

pub fn is_filter_group(filter: &Value) -> bool {
    matches!(
        filter_type_of(filter),
        FILTERS_JOINED_BY_AND | FILTERS_JOINED_BY_OR
    )
}

pub fn joins_by_or(filter: &Value) -> bool {
    filter_type_of(filter) == FILTERS_JOINED_BY_OR
}

struct FilterPlace {
    view: MapRef,
    filters: Option<ArrayRef>,
    group: Option<(MapRef, Option<ArrayRef>, bool)>,
}

fn filter_place(
    database: &MapRef,
    txn: &impl ReadTxn,
    database_id: &str,
    view_id: &str,
) -> Result<FilterPlace> {
    let view = view_of_database(database, txn, database_id, view_id)?;
    let filters = list_of(&view, txn, "filters")?;
    let first = filters.as_ref().and_then(|list| list.get(txn, 0));
    let group = match first {
        Some(out) if is_filter_group(&json_of(&out, txn)) => {
            let by_or = joins_by_or(&json_of(&out, txn));
            let Out::YMap(group) = out else {
                return Err(not_as_expected("The filter group of this view"));
            };
            let children = list_of(&group, txn, "children")?;
            Some((group, children, by_or))
        }
        _ => None,
    };
    Ok(FilterPlace {
        view,
        filters,
        group,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterAdded {
    pub id: String,
    pub joined_by_or: bool,
}

pub fn add_filter(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    field_id: &str,
    entries: &JsonMap<String, Value>,
) -> Result<FilterAdded> {
    let root = doc.get_or_insert_map("data");
    let place;
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        field_of_database(&database, &txn, database_id, field_id)?;
        place = filter_place(&database, &txn, database_id, view_id)?;
    }
    let id = new_short_id();
    let mut filter = entries.clone();
    filter.insert("id".into(), json!(id));
    filter.insert("field_id".into(), json!(field_id));
    filter.insert("filter_type".into(), json!(FILTER_OF_ONE_FIELD));

    let mut txn = doc.transact_mut();
    let mut joined_by_or = false;
    let list = match (place.group, place.filters) {
        (Some((_, Some(children), by_or)), _) => {
            joined_by_or = by_or;
            children
        }
        (Some((group, None, by_or)), _) => {
            joined_by_or = by_or;
            group.insert(&mut txn, "children", ArrayPrelim::default())
        }
        (None, Some(filters)) => filters,
        (None, None) => place
            .view
            .insert(&mut txn, "filters", ArrayPrelim::default()),
    };
    insert_map(&mut txn, &list, &filter)?;
    txn.commit();
    Ok(FilterAdded { id, joined_by_or })
}

fn find_filter(
    list: &ArrayRef,
    txn: &impl ReadTxn,
    matches: &dyn Fn(&Value) -> bool,
    found: &mut Vec<(ArrayRef, u32)>,
) {
    for (out, index) in list.iter(txn).zip(0u32..) {
        if matches(&json_of(&out, txn)) {
            found.push((list.clone(), index));
        } else if let Out::YMap(filter) = out {
            if let Some(Out::YArray(children)) = filter.get(txn, "children") {
                find_filter(&children, txn, matches, found);
            }
        }
    }
}

pub fn remove_filters(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    matches: &dyn Fn(&Value) -> bool,
) -> Result<usize> {
    let root = doc.get_or_insert_map("data");
    let place;
    let mut found = Vec::new();
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        place = filter_place(&database, &txn, database_id, view_id)?;
        let Some(filters) = &place.filters else {
            return Ok(0);
        };
        find_filter(filters, &txn, matches, &mut found);
    }
    let mut txn = doc.transact_mut();
    for (list, index) in found.iter().rev() {
        list.remove(&mut txn, *index);
    }
    if let (Some((_, Some(children), _)), Some(filters)) = (&place.group, &place.filters) {
        let group_is_still_first = filters
            .get(&txn, 0)
            .is_some_and(|out| is_filter_group(&json_of(&out, &txn)));
        if group_is_still_first && children.len(&txn) == 0 {
            filters.remove(&mut txn, 0);
        }
    }
    txn.commit();
    Ok(found.len())
}

#[derive(Debug, Clone, PartialEq)]
pub struct FormQuestion {
    pub field_id: String,
    pub required: bool,
    order: f64,
}

pub fn form_questions(form_fields: &Value, field_ids: &[String]) -> Vec<FormQuestion> {
    let decided = form_fields.get(FORM_DECIDED).is_some();
    let mut questions: Vec<FormQuestion> = field_ids
        .iter()
        .filter_map(|id| {
            let entry = form_fields.get(id);
            if entry.is_none() && decided {
                return None;
            }
            let flag = |key: &str, default: bool| {
                entry
                    .and_then(|entry| entry.get(key))
                    .and_then(Value::as_bool)
                    .unwrap_or(default)
            };
            flag("included", true).then(|| FormQuestion {
                field_id: id.clone(),
                required: flag("required", false),
                order: entry
                    .and_then(|entry| entry.get("order"))
                    .and_then(Value::as_f64)
                    .filter(|order| *order >= 0.0)
                    .unwrap_or(FORM_ORDER_UNSET),
            })
        })
        .collect();
    questions.sort_by(|a, b| a.order.total_cmp(&b.order));
    questions
}

pub fn set_question_required(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    field_id: &str,
    required: bool,
) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let view;
    let settings;
    let mut entries: Vec<(String, Option<MapRef>)> = Vec::new();
    let decided;
    {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        field_of_database(&database, &txn, database_id, field_id)?;
        view = view_of_database(&database, &txn, database_id, view_id)?;
        if stored_number(view.get(&txn, "layout")) != Some(LAYOUT_FORM) {
            return Err(Error::Validation(format!(
                "View {view_id} is not a form; only the questions of a form can be required."
            )));
        }
        settings = match view.get(&txn, "form_field_settings") {
            Some(Out::YMap(settings)) => Some(settings),
            None => None,
            Some(_) => return Err(not_as_expected("The questions of this form")),
        };
        let stored = settings
            .as_ref()
            .map_or(Value::Null, |map| json_of(&Out::YMap(map.clone()), &txn));
        decided = stored.get(FORM_DECIDED).is_some();
        let field_ids: Vec<String> = list_of(&view, &txn, "field_orders")?
            .map(|orders| {
                orders
                    .iter(&txn)
                    .filter_map(|out| Some(json_of(&out, &txn).get("id")?.as_str()?.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let questions = form_questions(&stored, &field_ids);
        if !questions.iter().any(|q| q.field_id == field_id) {
            return Err(Error::Validation(format!(
                "Field {field_id} is not a question of this form. Add it to the form in the web app first."
            )));
        }
        for question in questions {
            let entry = match settings
                .as_ref()
                .and_then(|map| map.get(&txn, &question.field_id))
            {
                Some(Out::YMap(entry)) => Some(entry),
                None => None,
                Some(_) => return Err(not_as_expected("A question of this form")),
            };
            entries.push((question.field_id, entry));
        }
    }
    let mut txn = doc.transact_mut();
    let settings = match settings {
        Some(settings) => settings,
        None => view.insert(&mut txn, "form_field_settings", MapPrelim::default()),
    };
    for (order, (id, entry)) in entries.into_iter().enumerate() {
        let is_the_one = id == field_id;
        if decided && !is_the_one {
            continue;
        }
        let entry = match entry {
            Some(entry) => entry,
            None => settings.insert(&mut txn, id, MapPrelim::default()),
        };
        if !decided {
            entry.insert(&mut txn, "included", true);
            entry.insert(&mut txn, "order", In::from(Any::from(order as i64)));
        }
        if is_the_one {
            entry.insert(&mut txn, "required", required);
        }
    }
    if !decided {
        let mark = settings.insert(&mut txn, FORM_DECIDED, MapPrelim::default());
        mark.insert(&mut txn, "included", false);
    }
    txn.commit();
    Ok(())
}
