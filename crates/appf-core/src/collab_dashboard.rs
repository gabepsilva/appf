use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use yrs::{
    Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, MapRef, Number, Out, ReadTxn, Transact,
};

use crate::error::{Error, Result};

const DASHBOARD_SETTINGS_KEY: &str = "9";
const DASHBOARD_OWNER_KEY: &str = "dashboard_owner";
const COPIED_VIEW_KEYS: [&str; 9] = [
    "field_orders",
    "field_settings",
    "form_field_settings",
    "filters",
    "groups",
    "layout_settings",
    "sorts",
    "calculations",
    "open_pages_in",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardWidget {
    pub view_id: String,
    pub database_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseView {
    pub layout: Option<i64>,
    pub name: String,
    pub dashboard_owner: Option<String>,
}

fn database_of(txn: &impl ReadTxn) -> Option<MapRef> {
    match txn.get_map("data")?.get(txn, "database") {
        Some(Out::YMap(database)) => Some(database),
        _ => None,
    }
}

fn views_of(txn: &impl ReadTxn) -> Option<MapRef> {
    match database_of(txn)?.get(txn, "views") {
        Some(Out::YMap(views)) => Some(views),
        _ => None,
    }
}

fn view_of(txn: &impl ReadTxn, view_id: &str) -> Option<MapRef> {
    match views_of(txn)?.get(txn, view_id) {
        Some(Out::YMap(view)) => Some(view),
        _ => None,
    }
}

fn existing_view(txn: &impl ReadTxn, view_id: &str) -> Result<MapRef> {
    view_of(txn, view_id)
        .ok_or_else(|| Error::Other(format!("The database has no view {view_id}.")))
}

fn whole_number(any: &Any) -> Option<i64> {
    match any {
        Any::Number(Number::Int(n)) => Some(*n),
        Any::Number(Number::Float(n)) if n.fract() == 0.0 => Some(*n as i64),
        Any::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn text_of(out: Option<Out>) -> Option<String> {
    match out {
        Some(Out::Any(Any::String(text))) if !text.is_empty() => Some(text.to_string()),
        _ => None,
    }
}

pub fn database_view(doc: &Doc, view_id: &str) -> Option<DatabaseView> {
    let txn = doc.transact();
    let view = view_of(&txn, view_id)?;
    let layout = match view.get(&txn, "layout") {
        Some(Out::Any(any)) => whole_number(&any),
        _ => None,
    };
    Some(DatabaseView {
        layout,
        name: text_of(view.get(&txn, "name")).unwrap_or_default(),
        dashboard_owner: text_of(view.get(&txn, DASHBOARD_OWNER_KEY)),
    })
}

fn settings_of(view: &MapRef, txn: &impl ReadTxn) -> Option<MapRef> {
    let Some(Out::YMap(settings)) = view.get(txn, "layout_settings") else {
        return None;
    };
    match settings.get(txn, DASHBOARD_SETTINGS_KEY) {
        Some(Out::YMap(dashboard)) => Some(dashboard),
        _ => None,
    }
}

fn stored_rows(dashboard: &MapRef, txn: &impl ReadTxn) -> Vec<Any> {
    match dashboard.get(txn, "rows") {
        Some(Out::Any(Any::Array(rows))) => rows.to_vec(),
        Some(Out::YArray(rows)) => rows
            .iter(txn)
            .filter_map(|out| match out {
                Out::Any(any) => Some(any),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn widgets_of(row: &Any) -> &[Any] {
    match row {
        Any::Map(row) => match row.get("widgets") {
            Some(Any::Array(widgets)) => widgets,
            _ => &[],
        },
        _ => &[],
    }
}

fn text_entry<'a>(map: &'a Any, key: &str) -> Option<&'a str> {
    match map {
        Any::Map(map) => match map.get(key) {
            Some(Any::String(text)) => Some(text),
            _ => None,
        },
        _ => None,
    }
}

pub fn dashboard_widgets(doc: &Doc, view_id: &str) -> Vec<DashboardWidget> {
    let txn = doc.transact();
    let Some(dashboard) = view_of(&txn, view_id).and_then(|view| settings_of(&view, &txn)) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut widgets = Vec::new();
    for row in stored_rows(&dashboard, &txn) {
        for widget in widgets_of(&row) {
            let (Some(view), Some(database)) = (
                text_entry(widget, "view_id"),
                text_entry(widget, "database_id"),
            ) else {
                continue;
            };
            if seen.insert(view.to_string()) {
                widgets.push(DashboardWidget {
                    view_id: view.to_string(),
                    database_id: database.to_string(),
                });
            }
        }
    }
    widgets
}

fn clone_value(out: Out, txn: &impl ReadTxn, what: &str) -> Result<In> {
    match out {
        Out::Any(any) => Ok(In::Any(any)),
        Out::YMap(map) => {
            let mut entries = Vec::new();
            for (key, value) in map.iter(txn) {
                entries.push((key.to_string(), clone_value(value, txn, what)?));
            }
            Ok(In::Map(MapPrelim::from_iter(entries)))
        }
        Out::YArray(array) => {
            let mut items = Vec::new();
            for value in array.iter(txn) {
                items.push(clone_value(value, txn, what)?);
            }
            Ok(In::Array(ArrayPrelim::from_iter(items)))
        }
        _ => Err(Error::Validation(format!(
            "{what} holds a kind of value that appf does not copy (no changes were written)."
        ))),
    }
}

pub fn copy_dashboard_setting(doc: &Doc, source: &str, target: &str) -> Result<bool> {
    let mut txn = doc.transact_mut();
    let source_view = existing_view(&txn, source)?;
    let target_view = existing_view(&txn, target)?;
    let Some(setting) = settings_of(&source_view, &txn) else {
        return Ok(false);
    };
    let copy = clone_value(Out::YMap(setting), &txn, &format!("The dashboard {source}"))?;
    let settings: MapRef = target_view.get_or_init(&mut txn, "layout_settings");
    settings.insert(&mut txn, DASHBOARD_SETTINGS_KEY, copy);
    Ok(true)
}

fn row_id(entry: &Any) -> Option<&str> {
    text_entry(entry, "id")
}

fn is_deleted(entry: &Any) -> bool {
    matches!(entry, Any::Map(map) if matches!(map.get("is_deleted"), Some(Any::Bool(true))))
}

fn row_orders_of(view: &MapRef, txn: &impl ReadTxn) -> Option<Vec<Any>> {
    match view.get(txn, "row_orders") {
        Some(Out::YArray(rows)) => Some(
            rows.iter(txn)
                .filter_map(|out| match out {
                    Out::Any(any) => Some(any),
                    _ => None,
                })
                .collect(),
        ),
        Some(Out::Any(Any::Array(rows))) => Some(rows.to_vec()),
        _ => None,
    }
}

fn inline_row_orders(txn: &impl ReadTxn) -> Option<Vec<Any>> {
    let database = database_of(txn)?;
    let views = views_of(txn)?;
    let inline_id = match database.get(txn, "metas") {
        Some(Out::YMap(metas)) => text_of(metas.get(txn, "iid")),
        _ => None,
    };
    if let Some(view) = inline_id.and_then(|id| match views.get(txn, &id) {
        Some(Out::YMap(view)) => Some(view),
        _ => None,
    }) {
        if let Some(rows) = row_orders_of(&view, txn) {
            return Some(rows);
        }
    }
    views.iter(txn).find_map(|(_, out)| match out {
        Out::YMap(view)
            if matches!(view.get(txn, "is_inline"), Some(Out::Any(Any::Bool(true)))) =>
        {
            row_orders_of(&view, txn)
        }
        _ => None,
    })
}

fn with_deleted(entry: &Any, deleted: bool) -> Any {
    match entry {
        Any::Map(map) => {
            let mut map: HashMap<String, Any> = (**map).clone();
            map.insert("is_deleted".into(), Any::Bool(deleted));
            Any::Map(Arc::new(map))
        }
        other => other.clone(),
    }
}

pub fn visible_row_orders(rows: &[Any], canonical: Option<&[Any]>) -> Vec<Any> {
    let canonical_deleted: HashMap<&str, bool> = canonical
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| Some((row_id(entry)?, is_deleted(entry))))
        .collect();
    let mut visible: Vec<Any> = Vec::new();
    let mut index_of: HashMap<String, usize> = HashMap::new();
    for entry in rows {
        let Some(id) = row_id(entry) else {
            continue;
        };
        let known = canonical_deleted.get(id).copied();
        let deleted = known.unwrap_or_else(|| is_deleted(entry));
        if deleted {
            continue;
        }
        let shown = match known {
            Some(known) if is_deleted(entry) != known => with_deleted(entry, known),
            _ => entry.clone(),
        };
        match index_of.get(id) {
            Some(&at) => visible[at] = shown,
            None => {
                index_of.insert(id.to_string(), visible.len());
                visible.push(shown);
            }
        }
    }
    visible
}

pub fn copy_view_configuration(doc: &Doc, source: &str, target: &str) -> Result<()> {
    let mut txn = doc.transact_mut();
    let source_view = existing_view(&txn, source)?;
    let target_view = existing_view(&txn, target)?;
    let what = format!("The view {source}");
    let mut copied = Vec::new();
    for key in COPIED_VIEW_KEYS {
        let value = match source_view.get(&txn, key) {
            Some(out) => Some(clone_value(out, &txn, &what)?),
            None => None,
        };
        copied.push((key, value));
    }
    let rows = row_orders_of(&source_view, &txn).map(|rows| {
        let canonical = inline_row_orders(&txn);
        visible_row_orders(&rows, canonical.as_deref())
    });
    for (key, value) in copied {
        match value {
            Some(value) => {
                target_view.insert(&mut txn, key, value);
            }
            None => {
                target_view.remove(&mut txn, key);
            }
        }
    }
    match rows {
        Some(rows) => {
            target_view.insert(&mut txn, "row_orders", ArrayPrelim::from_iter(rows));
        }
        None => {
            target_view.remove(&mut txn, "row_orders");
        }
    }
    Ok(())
}

pub fn set_dashboard_owner(doc: &Doc, view_id: &str, owner: &str) -> Result<()> {
    let mut txn = doc.transact_mut();
    let view = existing_view(&txn, view_id)?;
    view.insert(&mut txn, DASHBOARD_OWNER_KEY, owner);
    Ok(())
}

fn remapped_widget(widget: &Any, copies: &HashMap<String, String>) -> Option<Any> {
    let Any::Map(map) = widget else {
        return None;
    };
    let copy = copies.get(text_entry(widget, "view_id")?)?;
    let mut map: HashMap<String, Any> = (**map).clone();
    map.insert("view_id".into(), Any::String(copy.as_str().into()));
    Some(Any::Map(Arc::new(map)))
}

fn remapped_row(row: &Any, copies: &HashMap<String, String>) -> Option<Any> {
    let Any::Map(map) = row else {
        return None;
    };
    let widgets = widgets_of(row);
    let changed: Vec<Option<Any>> = widgets
        .iter()
        .map(|widget| remapped_widget(widget, copies))
        .collect();
    if changed.iter().all(Option::is_none) {
        return None;
    }
    let widgets: Vec<Any> = widgets
        .iter()
        .zip(changed)
        .map(|(widget, copy)| copy.unwrap_or_else(|| widget.clone()))
        .collect();
    let mut map: HashMap<String, Any> = (**map).clone();
    map.insert("widgets".into(), Any::Array(widgets.into()));
    Some(Any::Map(Arc::new(map)))
}

pub fn remap_dashboard_widgets(
    doc: &Doc,
    view_id: &str,
    copies: &HashMap<String, String>,
) -> Result<()> {
    let mut txn = doc.transact_mut();
    let view = existing_view(&txn, view_id)?;
    let Some(dashboard) = settings_of(&view, &txn) else {
        return Ok(());
    };
    let rows = stored_rows(&dashboard, &txn);
    let changed: Vec<Option<Any>> = rows.iter().map(|row| remapped_row(row, copies)).collect();
    if changed.iter().all(Option::is_none) {
        return Ok(());
    }
    let rows: Vec<Any> = rows
        .iter()
        .zip(changed)
        .map(|(row, copy)| copy.unwrap_or_else(|| row.clone()))
        .collect();
    dashboard.insert(&mut txn, "rows", Any::Array(rows.into()));
    Ok(())
}
