use serde_json::{json, Map as JsonMap, Value};
use yrs::types::ToJson;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, Transact,
};

use crate::collab_edit::{
    database_map, expect_map, field_of_database, new_short_id, not_as_expected, stored_number,
    value_to_in, Stamp, FIELD_TYPE_CHECKBOX, FIELD_TYPE_CREATED_BY, FIELD_TYPE_CREATED_TIME,
    FIELD_TYPE_DATE_TIME, FIELD_TYPE_LAST_EDITED_BY, FIELD_TYPE_LAST_EDITED_TIME,
    FIELD_TYPE_MULTI_SELECT, FIELD_TYPE_NUMBER, FIELD_TYPE_PERSON, FIELD_TYPE_RELATION,
    FIELD_TYPE_RICH_TEXT, FIELD_TYPE_SINGLE_SELECT, FIELD_TYPE_URL,
};
use crate::error::{Error, Result};
use crate::number_groups::{NumberGroups, NumberRange, EXACT_VALUES, RANGES};

pub const LAYOUT_GRID: i64 = 0;
pub const LAYOUT_BOARD: i64 = 1;
pub const LAYOUT_LIST: i64 = 4;
pub const LAYOUT_GALLERY: i64 = 5;
pub const LAYOUT_CALENDAR: i64 = 2;
pub const LAYOUT_FORM: i64 = 7;
pub const LAYOUT_TIMELINE: i64 = 8;
pub const FILTERS_JOINED_BY_AND: i64 = 0;
pub const FILTERS_JOINED_BY_OR: i64 = 1;
pub const FILTER_OF_ONE_FIELD: i64 = 2;

const FORM_DECIDED: &str = "__form_decided__";
const FORM_ORDER_UNSET: f64 = 0xffff_ffff_u32 as f64;
const CHECKED_GROUP: &str = "Yes";
const UNCHECKED_GROUP: &str = "No";
const HIDE_NO_STATUS: &str = "hide_ungrouped_column";
pub const HIDE_EMPTY_GROUPS: &str = "hide_empty_groups";
const SHOWN_EMPTY_GROUPS: &str = "shown_empty_group_ids";
pub const GROUPED_LAYOUTS: [i64; 4] = [LAYOUT_GRID, LAYOUT_LIST, LAYOUT_GALLERY, LAYOUT_TIMELINE];
const GROUPED_WHAT: &str = "a grid, a list, a gallery or a timeline";
pub const START_FIELD: &str = "field_id";
pub const END_FIELD: &str = "end_field_id";

pub(crate) fn view_of_database(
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

pub(crate) fn list_of(view: &MapRef, txn: &impl ReadTxn, key: &str) -> Result<Option<ArrayRef>> {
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

fn views_of(database: &MapRef, txn: &impl ReadTxn) -> Result<MapRef> {
    expect_map(
        database
            .get(txn, "views")
            .ok_or_else(|| not_as_expected("The list of views"))?,
        "database/views",
    )
}

pub(crate) fn stamp_view(txn: &mut yrs::TransactionMut, view: &MapRef) {
    let stamp = Stamp::like(view.get(txn, "modified_at").as_ref());
    view.insert(txn, "modified_at", stamp.any());
}

pub fn rename_view(doc: &Doc, database_id: &str, view_id: &str, name: &str) -> Result<()> {
    let root = doc.get_or_insert_map("data");
    let view = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        view_of_database(&database, &txn, database_id, view_id)?
    };
    let mut txn = doc.transact_mut();
    view.insert(&mut txn, "name", name);
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(())
}

pub fn remove_view(doc: &Doc, database_id: &str, view_id: &str) -> Result<bool> {
    let root = doc.get_or_insert_map("data");
    let views = {
        let txn = doc.transact();
        let database = database_map(&root, &txn, database_id)?;
        let views = views_of(&database, &txn)?;
        if views.get(&txn, view_id).is_none() {
            return Ok(false);
        }
        views
    };
    let mut txn = doc.transact_mut();
    views.remove(&mut txn, view_id);
    txn.commit();
    Ok(true)
}

pub(crate) fn view_with_layout(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    layouts: &[i64],
    what: &str,
) -> Result<(MapRef, MapRef)> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let database = database_map(&root, &txn, database_id)?;
    let view = view_of_database(&database, &txn, database_id, view_id)?;
    let layout = stored_number(view.get(&txn, "layout")).unwrap_or(0);
    if !layouts.contains(&layout) {
        return Err(Error::Validation(format!("View {view_id} is not {what}.")));
    }
    Ok((database, view))
}

pub(crate) fn layout_settings(
    txn: &mut yrs::TransactionMut,
    view: &MapRef,
    layout: i64,
) -> Result<MapRef> {
    let all = match view.get(txn, "layout_settings") {
        Some(Out::YMap(all)) => all,
        None => view.insert(txn, "layout_settings", MapPrelim::default()),
        Some(_) => return Err(not_as_expected("The layout settings of this view")),
    };
    let key = layout.to_string();
    match all.get(txn, &key) {
        Some(Out::YMap(settings)) => Ok(settings),
        None => Ok(all.insert(txn, key, MapPrelim::default())),
        Some(_) => Err(not_as_expected("The layout settings of this view")),
    }
}

pub fn can_group_a_board(field_type: i64) -> bool {
    matches!(
        field_type,
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT | FIELD_TYPE_CHECKBOX
    )
}

pub fn can_place_on_dates(field_type: i64) -> bool {
    matches!(
        field_type,
        FIELD_TYPE_DATE_TIME | FIELD_TYPE_CREATED_TIME | FIELD_TYPE_LAST_EDITED_TIME
    )
}

pub fn board_group_ids(field_id: &str, field_type: i64, option_ids: &[String]) -> Vec<String> {
    if field_type == FIELD_TYPE_CHECKBOX {
        return vec![CHECKED_GROUP.to_string(), UNCHECKED_GROUP.to_string()];
    }
    std::iter::once(field_id.to_string())
        .chain(option_ids.iter().cloned())
        .collect()
}

pub fn group_board_by(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    field_id: &str,
    option_ids: &[String],
) -> Result<String> {
    let (database, view) = view_with_layout(doc, database_id, view_id, &[LAYOUT_BOARD], "a board")?;
    let (field_type, groups) = {
        let txn = doc.transact();
        let (_, field) = field_of_database(&database, &txn, database_id, field_id)?;
        let field_type = stored_number(field.get(&txn, "ty")).unwrap_or(-1);
        (field_type, list_of(&view, &txn, "groups")?)
    };
    if !can_group_a_board(field_type) {
        return Err(Error::Validation(format!(
            "A board is grouped by a select, multi select or checkbox field; field {field_id} is none of them."
        )));
    }
    let id = format!("g:{}", new_short_id());
    let mut txn = doc.transact_mut();
    let groups = match groups {
        Some(groups) => {
            let count = groups.len(&txn);
            groups.remove_range(&mut txn, 0, count);
            groups
        }
        None => view.insert(&mut txn, "groups", ArrayPrelim::default()),
    };
    let setting = groups.push_back(&mut txn, MapPrelim::default());
    setting.insert(&mut txn, "id", id.as_str());
    setting.insert(&mut txn, "field_id", field_id);
    setting.insert(&mut txn, "ty", In::from(Any::from(field_type)));
    setting.insert(&mut txn, "content", "");
    setting.insert(&mut txn, "collapsed_group_ids", ArrayPrelim::default());
    let columns = setting.insert(&mut txn, "groups", ArrayPrelim::default());
    for group in board_group_ids(field_id, field_type, option_ids) {
        let column = columns.push_back(&mut txn, MapPrelim::default());
        column.insert(&mut txn, "id", group);
        column.insert(&mut txn, "visible", true);
    }
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardGroup {
    pub id: String,
    pub visible: bool,
    pub no_status: bool,
}

pub fn board_groups(view_groups: &[Value]) -> Option<(String, Vec<BoardGroup>)> {
    let setting = view_groups.first()?;
    let field_id = setting.get("field_id")?.as_str()?.to_string();
    let groups = setting
        .get("groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|group| {
            let id = group.get("id")?.as_str()?.to_string();
            Some(BoardGroup {
                no_status: id == field_id,
                visible: group
                    .get("visible")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                id,
            })
        })
        .collect();
    Some((field_id, groups))
}

pub fn set_group_visible(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    group_id: &str,
    visible: bool,
) -> Result<()> {
    let (_, view) = view_with_layout(doc, database_id, view_id, &[LAYOUT_BOARD], "a board")?;
    let (setting, found) = {
        let txn = doc.transact();
        let setting = match list_of(&view, &txn, "groups")?.and_then(|list| list.get(&txn, 0)) {
            Some(Out::YMap(setting)) => setting,
            _ => {
                return Err(Error::Validation(format!(
                    "Board {view_id} is not grouped by a field yet."
                )))
            }
        };
        let columns = list_of(&setting, &txn, "groups")?;
        let found = columns.and_then(|columns| {
            index_in(&columns, &txn, |group| {
                group.get("id") == Some(&json!(group_id))
            })
            .map(|(index, out, value)| (columns, index, out, value))
        });
        (setting, found)
    };
    let Some((columns, index, out, mut value)) = found else {
        return Err(Error::Validation(format!(
            "Board {view_id} has no group {group_id}."
        )));
    };
    let is_no_status = {
        let txn = doc.transact();
        json_of(&Out::YMap(setting.clone()), &txn).get("field_id") == Some(&json!(group_id))
    };
    let mut txn = doc.transact_mut();
    if let Out::YMap(group) = out {
        group.insert(&mut txn, "visible", visible);
    } else {
        if let Some(entries) = value.as_object_mut() {
            entries.insert("visible".into(), json!(visible));
        }
        columns.remove(&mut txn, index);
        columns.insert(&mut txn, index, value_to_in(&value)?);
    }
    if is_no_status {
        let settings = layout_settings(&mut txn, &view, LAYOUT_BOARD)?;
        settings.insert(&mut txn, HIDE_NO_STATUS, !visible);
    }
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(())
}

pub fn set_board_flag(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    key: &str,
    value: bool,
) -> Result<()> {
    let (_, view) = view_with_layout(doc, database_id, view_id, &[LAYOUT_BOARD], "a board")?;
    let mut txn = doc.transact_mut();
    let settings = layout_settings(&mut txn, &view, LAYOUT_BOARD)?;
    settings.insert(&mut txn, key, value);
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(())
}

pub fn set_date_field(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    key: &str,
    field_id: Option<&str>,
) -> Result<()> {
    let layouts: &[i64] = if key == END_FIELD {
        &[LAYOUT_TIMELINE]
    } else {
        &[LAYOUT_CALENDAR, LAYOUT_TIMELINE]
    };
    let what = if key == END_FIELD {
        "a timeline"
    } else {
        "a calendar or a timeline"
    };
    let (database, view) = view_with_layout(doc, database_id, view_id, layouts, what)?;
    let layout = {
        let txn = doc.transact();
        if let Some(field_id) = field_id {
            let (_, field) = field_of_database(&database, &txn, database_id, field_id)?;
            if !can_place_on_dates(stored_number(field.get(&txn, "ty")).unwrap_or(-1)) {
                return Err(Error::Validation(format!(
                    "Field {field_id} is not a date, created time or last edited time field."
                )));
            }
        }
        stored_number(view.get(&txn, "layout")).unwrap_or(0)
    };
    let mut txn = doc.transact_mut();
    let settings = layout_settings(&mut txn, &view, layout)?;
    match field_id {
        Some(id) => settings.insert(&mut txn, key, id),
        None => settings.insert(&mut txn, key, Any::Null),
    };
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(())
}

pub fn can_group_a_view(field_type: i64) -> bool {
    matches!(
        field_type,
        FIELD_TYPE_RICH_TEXT
            | FIELD_TYPE_NUMBER
            | FIELD_TYPE_URL
            | FIELD_TYPE_CHECKBOX
            | FIELD_TYPE_SINGLE_SELECT
            | FIELD_TYPE_MULTI_SELECT
            | FIELD_TYPE_DATE_TIME
            | FIELD_TYPE_RELATION
            | FIELD_TYPE_PERSON
            | FIELD_TYPE_CREATED_BY
            | FIELD_TYPE_LAST_EDITED_BY
    )
}

pub fn has_fixed_groups(field_type: i64) -> bool {
    matches!(
        field_type,
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT | FIELD_TYPE_CHECKBOX
    )
}

pub fn date_groups_content(condition: i64) -> String {
    format!("{{\"hide_empty\":false,\"condition\":{condition}}}")
}

pub fn view_group_content(field_type: i64) -> String {
    match field_type {
        FIELD_TYPE_DATE_TIME => date_groups_content(0),
        FIELD_TYPE_NUMBER => NumberGroups::default().content(),
        _ => String::new(),
    }
}

pub fn view_group_ids(field_id: &str, field_type: i64, option_ids: &[String]) -> Vec<String> {
    if has_fixed_groups(field_type) {
        return board_group_ids(field_id, field_type, option_ids);
    }
    if field_type == FIELD_TYPE_NUMBER {
        return NumberGroups::default().group_ids(field_id, &[]);
    }
    vec![field_id.to_string()]
}

pub fn number_group_label(id: &str) -> Option<String> {
    let rest = id.strip_prefix("number_")?;
    let pair = |rest: &str| {
        rest.split_once('_')
            .map(|(a, b)| (a.to_string(), b.to_string()))
    };
    if let Some(value) = rest.strip_prefix("below_") {
        return Some(format!("Below {value}"));
    }
    if let Some(value) = rest.strip_prefix("above_") {
        return Some(format!("Above {value}"));
    }
    if let Some(value) = rest.strip_prefix("value_") {
        return Some(value.to_string());
    }
    if let Some((low, high)) = rest.strip_prefix("interval_closed_").and_then(pair) {
        return Some(format!("{low}–{high}"));
    }
    if let Some((low, high)) = rest.strip_prefix("interval_").and_then(pair) {
        return Some(format!("{low}–<{high}"));
    }
    let (low, high) = rest.strip_prefix("range_").and_then(pair)?;
    Some(format!("{low} to {high}"))
}

fn grouped_view(doc: &Doc, database_id: &str, view_id: &str) -> Result<(MapRef, MapRef, i64)> {
    let (database, view) =
        view_with_layout(doc, database_id, view_id, &GROUPED_LAYOUTS, GROUPED_WHAT)?;
    let layout = {
        let txn = doc.transact();
        stored_number(view.get(&txn, "layout")).unwrap_or(LAYOUT_GRID)
    };
    Ok((database, view, layout))
}

pub fn group_view_by(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    field_id: &str,
    option_ids: &[String],
) -> Result<String> {
    let (database, view, layout) = grouped_view(doc, database_id, view_id)?;
    let (field_type, groups) = {
        let txn = doc.transact();
        let (_, field) = field_of_database(&database, &txn, database_id, field_id)?;
        let field_type = stored_number(field.get(&txn, "ty")).unwrap_or(-1);
        (field_type, list_of(&view, &txn, "groups")?)
    };
    if !can_group_a_view(field_type) {
        return Err(Error::Validation(format!(
            "A grid, a list, a gallery or a timeline is grouped by a text, number, URL, checkbox, select, \
             multi select, date, relation, person, created by or last edited by field; field {field_id} is none of them."
        )));
    }
    let id = format!("g:{}", new_short_id());
    let mut txn = doc.transact_mut();
    let groups = match groups {
        Some(groups) => {
            let count = groups.len(&txn);
            groups.remove_range(&mut txn, 0, count);
            groups
        }
        None => view.insert(&mut txn, "groups", ArrayPrelim::default()),
    };
    let setting = groups.push_back(&mut txn, MapPrelim::default());
    setting.insert(&mut txn, "id", id.as_str());
    setting.insert(&mut txn, "field_id", field_id);
    setting.insert(&mut txn, "ty", In::from(Any::from(field_type)));
    setting.insert(&mut txn, "content", view_group_content(field_type));
    setting.insert(&mut txn, "collapsed_group_ids", ArrayPrelim::default());
    let columns = setting.insert(&mut txn, "groups", ArrayPrelim::default());
    for group in view_group_ids(field_id, field_type, option_ids) {
        let column = columns.push_back(&mut txn, MapPrelim::default());
        column.insert(&mut txn, "id", group);
        column.insert(&mut txn, "visible", true);
    }
    let settings = layout_settings(&mut txn, &view, layout)?;
    if settings.get(&txn, HIDE_EMPTY_GROUPS).is_none() {
        settings.insert(&mut txn, HIDE_EMPTY_GROUPS, true);
    }
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(id)
}

pub fn clear_view_grouping(doc: &Doc, database_id: &str, view_id: &str) -> Result<bool> {
    let (_, view, _) = grouped_view(doc, database_id, view_id)?;
    let groups = {
        let txn = doc.transact();
        list_of(&view, &txn, "groups")?
    };
    let mut txn = doc.transact_mut();
    let Some(groups) = groups.filter(|groups| groups.len(&txn) > 0) else {
        return Ok(false);
    };
    let count = groups.len(&txn);
    groups.remove_range(&mut txn, 0, count);
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(true)
}

fn first_grouping(view: &MapRef, txn: &impl ReadTxn, view_id: &str) -> Result<MapRef> {
    match list_of(view, txn, "groups")?.and_then(|list| list.get(txn, 0)) {
        Some(Out::YMap(setting)) => Ok(setting),
        _ => Err(Error::Validation(format!(
            "View {view_id} is not grouped by a field yet."
        ))),
    }
}

pub fn set_view_group_visible(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    group_id: &str,
    visible: bool,
) -> Result<()> {
    let (_, view, _) = grouped_view(doc, database_id, view_id)?;
    let (columns, found) = {
        let txn = doc.transact();
        let setting = first_grouping(&view, &txn, view_id)?;
        let columns = match list_of(&setting, &txn, "groups")? {
            Some(columns) => columns,
            None => return Err(not_as_expected("The groups of this view")),
        };
        let found = index_in(&columns, &txn, |group| {
            group.get("id") == Some(&json!(group_id))
        });
        (columns, found)
    };
    let mut txn = doc.transact_mut();
    match found {
        Some((_, Out::YMap(group), _)) => {
            group.insert(&mut txn, "visible", visible);
        }
        Some((index, _, mut value)) => {
            if let Some(entries) = value.as_object_mut() {
                entries.insert("visible".into(), json!(visible));
            }
            columns.remove(&mut txn, index);
            columns.insert(&mut txn, index, value_to_in(&value)?);
        }
        None => {
            let column = columns.push_back(&mut txn, MapPrelim::default());
            column.insert(&mut txn, "id", group_id);
            column.insert(&mut txn, "visible", visible);
        }
    }
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(())
}

pub fn set_view_hide_empty(doc: &Doc, database_id: &str, view_id: &str, hide: bool) -> Result<()> {
    let (_, view, layout) = grouped_view(doc, database_id, view_id)?;
    let mut txn = doc.transact_mut();
    let settings = layout_settings(&mut txn, &view, layout)?;
    settings.insert(&mut txn, HIDE_EMPTY_GROUPS, hide);
    if !hide && settings.get(&txn, SHOWN_EMPTY_GROUPS).is_some() {
        settings.insert(&mut txn, SHOWN_EMPTY_GROUPS, ArrayPrelim::default());
    }
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(())
}

pub fn set_date_groups(doc: &Doc, database_id: &str, view_id: &str, condition: i64) -> Result<()> {
    let (database, view, _) = grouped_view(doc, database_id, view_id)?;
    let (setting, field_id, hide_empty, unchanged) = {
        let txn = doc.transact();
        let setting = first_grouping(&view, &txn, view_id)?;
        let field_id = match setting.get(&txn, "field_id") {
            Some(Out::Any(Any::String(id))) => id.to_string(),
            _ => return Err(not_as_expected("The grouping of this view")),
        };
        let (_, field) = field_of_database(&database, &txn, database_id, &field_id)?;
        if stored_number(field.get(&txn, "ty")) != Some(FIELD_TYPE_DATE_TIME) {
            return Err(Error::Validation(format!(
                "View {view_id} is not grouped by a date field."
            )));
        }
        let content: Value = match setting.get(&txn, "content") {
            Some(Out::Any(Any::String(text))) => serde_json::from_str(&text).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        let hide_empty = content
            .get("hide_empty")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let unchanged = content.get("condition").and_then(Value::as_i64) == Some(condition);
        (setting, field_id, hide_empty, unchanged)
    };
    if unchanged {
        return Ok(());
    }
    let content = format!("{{\"hide_empty\":{hide_empty},\"condition\":{condition}}}");
    let mut txn = doc.transact_mut();
    setting.insert(&mut txn, "content", content);
    if let Some(Out::YArray(columns)) = setting.get(&txn, "groups") {
        let mut index = columns.len(&txn);
        while index > 0 {
            index -= 1;
            let keep = match columns.get(&txn, index) {
                Some(column) => json_of(&column, &txn).get("id") == Some(&json!(field_id)),
                None => true,
            };
            if !keep {
                columns.remove(&mut txn, index);
            }
        }
    }
    if let Some(Out::YArray(collapsed)) = setting.get(&txn, "collapsed_group_ids") {
        let mut index = collapsed.len(&txn);
        while index > 0 {
            index -= 1;
            let keep = collapsed
                .get(&txn, index)
                .is_some_and(|id| json_of(&id, &txn) == json!(field_id));
            if !keep {
                collapsed.remove(&mut txn, index);
            }
        }
    }
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NumberGroupChange {
    pub range: Option<NumberRange>,
    pub exact: bool,
    pub descending: Option<bool>,
}

pub fn number_groups_of(content: Option<&str>) -> NumberGroups {
    content.map_or_else(NumberGroups::default, NumberGroups::read)
}

pub fn set_number_groups(
    doc: &Doc,
    database_id: &str,
    view_id: &str,
    change: &NumberGroupChange,
    values: &[f64],
) -> Result<()> {
    let (database, view, _) = grouped_view(doc, database_id, view_id)?;
    let (setting, field_id, mut groups, shown) = {
        let txn = doc.transact();
        let setting = first_grouping(&view, &txn, view_id)?;
        let field_id = match setting.get(&txn, "field_id") {
            Some(Out::Any(Any::String(id))) => id.to_string(),
            _ => return Err(not_as_expected("The grouping of this view")),
        };
        let (_, field) = field_of_database(&database, &txn, database_id, &field_id)?;
        if stored_number(field.get(&txn, "ty")) != Some(FIELD_TYPE_NUMBER) {
            return Err(Error::Validation(format!(
                "View {view_id} is not grouped by a number field."
            )));
        }
        let groups = match setting.get(&txn, "content") {
            Some(Out::Any(Any::String(text))) => NumberGroups::read(&text),
            _ => NumberGroups::default(),
        };
        let shown: Vec<(String, bool)> = match list_of(&setting, &txn, "groups")? {
            Some(columns) => columns
                .iter(&txn)
                .map(|column| json_of(&column, &txn))
                .map(|column| {
                    (
                        column
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        column
                            .get("visible")
                            .and_then(Value::as_bool)
                            .unwrap_or(true),
                    )
                })
                .collect(),
            None => Vec::new(),
        };
        (setting, field_id, groups, shown)
    };
    if let Some(range) = &change.range {
        groups.mode = RANGES;
        groups.range = range.clone();
    }
    if change.exact {
        groups.mode = EXACT_VALUES;
    }
    if let Some(descending) = change.descending {
        groups.descending = descending;
    }
    let mut txn = doc.transact_mut();
    setting.insert(&mut txn, "content", groups.content());
    let columns = setting.insert(&mut txn, "groups", ArrayPrelim::default());
    for id in groups.group_ids(&field_id, values) {
        let visible = shown
            .iter()
            .find(|(shown_id, _)| *shown_id == id)
            .is_none_or(|(_, visible)| *visible);
        let column = columns.push_back(&mut txn, MapPrelim::default());
        column.insert(&mut txn, "id", id);
        column.insert(&mut txn, "visible", visible);
    }
    stamp_view(&mut txn, &view);
    txn.commit();
    Ok(())
}
