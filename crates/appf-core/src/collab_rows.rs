use serde_json::Value;
use uuid::Uuid;
use yrs::updates::encoder::Encode;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, GetString, In, Map, MapPrelim, MapRef, Out, ReadTxn,
    StateVector, Transact, TransactionMut,
};

use crate::collab_edit::{
    database_map, now_unix, Stamp, FIELD_TYPE_CREATED_BY, FIELD_TYPE_LAST_EDITED_BY,
    FIELD_TYPE_RICH_TEXT,
};
use crate::collab_fields::row_map;
use crate::error::{Error, Result};

pub const META_ICON: &str = "icon_id";
pub const META_COVER: &str = "cover_id";
pub const META_DOCUMENT: &str = "document_id";
pub const META_DOCUMENT_EMPTY: &str = "is_document_empty";
pub const NEW_ROW_HEIGHT: i64 = 36;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spot {
    Before(String),
    After(String),
}

impl Spot {
    pub fn anchor(&self) -> &str {
        match self {
            Spot::Before(id) | Spot::After(id) => id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InViews<'a> {
    One(&'a str),
    AllWithTheAnchor,
}

pub fn row_meta_key(row_id: &str, key: &str) -> String {
    let namespace = Uuid::parse_str(row_id).unwrap_or_else(|_| Uuid::new_v4());
    Uuid::new_v5(&namespace, key.as_bytes()).to_string()
}

pub fn row_document_id(row_id: &str) -> String {
    row_meta_key(row_id, META_DOCUMENT)
}

pub(crate) fn shown_index(orders: &ArrayRef, txn: &impl ReadTxn, row_id: &str) -> Option<u32> {
    orders
        .iter(txn)
        .position(|out| {
            let Out::Any(Any::Map(entry)) = out else {
                return false;
            };
            let is = matches!(entry.get("id"), Some(Any::String(id)) if id.as_ref() == row_id);
            is && !matches!(entry.get("is_deleted"), Some(Any::Bool(true)))
        })
        .map(|index| index as u32)
}

fn orders_of(view: &MapRef, txn: &impl ReadTxn) -> Option<ArrayRef> {
    match view.get(txn, "row_orders") {
        Some(Out::YArray(orders)) => Some(orders),
        _ => None,
    }
}

fn views_by_id(
    root: &MapRef,
    txn: &impl ReadTxn,
    database_id: &str,
) -> Result<Vec<(String, MapRef)>> {
    let database = database_map(root, txn, database_id)?;
    match database.get(txn, "views") {
        Some(Out::YMap(views)) => Ok(views
            .iter(txn)
            .filter_map(|(id, view)| match view {
                Out::YMap(view) => Some((id.to_string(), view)),
                _ => None,
            })
            .collect()),
        _ => Err(Error::Other(format!(
            "Database collab {database_id} has no database/views map."
        ))),
    }
}

pub fn place_row(
    doc: &Doc,
    database_id: &str,
    row_id: &str,
    spot: &Spot,
    views: InViews<'_>,
) -> Result<Vec<String>> {
    if row_id == spot.anchor() {
        return Err(Error::Validation(format!(
            "Row {row_id} cannot go before or after itself."
        )));
    }
    let root = doc.get_or_insert_map("data");
    let chosen: Vec<(String, ArrayRef)> = {
        let txn = doc.transact();
        let mut chosen = Vec::new();
        for (id, view) in views_by_id(&root, &txn, database_id)? {
            if let InViews::One(wanted) = views {
                if id != wanted {
                    continue;
                }
            }
            if let Some(orders) = orders_of(&view, &txn) {
                chosen.push((id, orders));
            }
        }
        chosen
    };
    if let InViews::One(wanted) = views {
        if chosen.is_empty() {
            return Err(Error::Validation(format!(
                "Database {database_id} has no view {wanted} with rows."
            )));
        }
    }
    let mut txn = doc.transact_mut();
    let mut placed = Vec::new();
    for (view_id, orders) in chosen {
        let anchor = shown_index(&orders, &txn, spot.anchor());
        let from = shown_index(&orders, &txn, row_id);
        let (Some(anchor), Some(from)) = (anchor, from) else {
            if let InViews::One(_) = views {
                let missing = if anchor.is_none() {
                    spot.anchor()
                } else {
                    row_id
                };
                return Err(Error::Validation(format!(
                    "Row {missing} is not in view {view_id}."
                )));
            }
            continue;
        };
        if move_entry(&orders, &mut txn, from, anchor, spot) {
            placed.push(view_id);
        }
    }
    txn.commit();
    Ok(placed)
}

pub(crate) fn move_entry(
    orders: &ArrayRef,
    txn: &mut TransactionMut,
    from: u32,
    anchor: u32,
    spot: &Spot,
) -> bool {
    let entry = match orders.get(txn, from) {
        Some(Out::Any(entry)) => entry,
        _ => return false,
    };
    let target = match spot {
        Spot::Before(_) => anchor,
        Spot::After(_) => anchor + 1,
    };
    let target = if target > from { target - 1 } else { target };
    if target != from {
        orders.remove(txn, from);
        orders.insert(txn, target, In::from(entry));
    }
    true
}

pub fn views_with_row(doc: &Doc, database_id: &str, row_id: &str) -> Result<Vec<String>> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let mut found = Vec::new();
    for (id, view) in views_by_id(&root, &txn, database_id)? {
        let has = orders_of(&view, &txn).is_some_and(|o| shown_index(&o, &txn, row_id).is_some());
        if has {
            found.push(id);
        }
    }
    Ok(found)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RowLook {
    pub icon: Option<String>,
    pub cover: Option<Value>,
    pub document_empty: Option<bool>,
}

fn meta_of(root: &MapRef, txn: &impl ReadTxn) -> Option<MapRef> {
    match root.get(txn, "meta") {
        Some(Out::YMap(meta)) => Some(meta),
        _ => None,
    }
}

pub fn row_look(doc: &Doc, row_id: &str) -> RowLook {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let Some(meta) = meta_of(&root, &txn) else {
        return RowLook::default();
    };
    let text = |key: &str| match meta.get(&txn, &row_meta_key(row_id, key)) {
        Some(Out::Any(Any::String(text))) if !text.is_empty() => Some(text.to_string()),
        _ => None,
    };
    let document_empty = match meta.get(&txn, &row_meta_key(row_id, META_DOCUMENT_EMPTY)) {
        Some(Out::Any(Any::Bool(flag))) => Some(flag),
        _ => None,
    };
    RowLook {
        icon: text(META_ICON),
        cover: text(META_COVER).and_then(|raw| serde_json::from_str::<Value>(&raw).ok()),
        document_empty,
    }
}

pub fn set_row_meta(doc: &Doc, row_id: &str, key: &str, value: &str) -> Result<bool> {
    let row = row_map(doc, row_id)?;
    let root = doc.get_or_insert_map("data");
    let meta_key = row_meta_key(row_id, key);
    let mut txn = doc.transact_mut();
    let meta = match root.get(&txn, "meta") {
        Some(Out::YMap(meta)) => meta,
        Some(_) => {
            return Err(Error::Validation(format!(
                "Row {row_id} keeps its icon and cover in a form appf does not know. Nothing was changed."
            )))
        }
        None => root.insert(&mut txn, "meta", MapPrelim::default()),
    };
    let same = match meta.get(&txn, &meta_key) {
        Some(Out::Any(Any::String(now))) => now.as_ref() == value,
        None => value.is_empty(),
        _ => false,
    };
    if same {
        return Ok(false);
    }
    meta.insert(&mut txn, meta_key, In::from(value));
    let stamp = Stamp::like(row.get(&txn, "last_modified").as_ref());
    row.insert(&mut txn, "last_modified", In::from(stamp.any()));
    txn.commit();
    Ok(true)
}

fn copy_of(out: &Out, txn: &impl ReadTxn) -> In {
    match out {
        Out::Any(any) => In::from(any.clone()),
        Out::YArray(array) => {
            let items: Vec<In> = array.iter(txn).map(|item| copy_of(&item, txn)).collect();
            In::from(ArrayPrelim::from(items))
        }
        Out::YMap(map) => {
            let entries: Vec<(String, In)> = map
                .iter(txn)
                .map(|(key, value)| (key.to_string(), copy_of(&value, txn)))
                .collect();
            In::from(MapPrelim::from_iter(entries))
        }
        Out::YText(text) => In::from(text.get_string(txn)),
        _ => In::from(Any::Null),
    }
}

fn number_in(out: Option<Out>) -> Option<i64> {
    match out? {
        Out::Any(any @ Any::Number(_)) => {
            serde_json::to_value(&any).ok()?.as_f64().map(|n| n as i64)
        }
        Out::Any(Any::String(text)) => text.parse().ok(),
        _ => None,
    }
}

fn copied_cell(cell: &MapRef, txn: &impl ReadTxn, now: &str) -> MapPrelim {
    let stored = number_in(cell.get(txn, "field_type"));
    let source = number_in(cell.get(txn, "source_field_type"));
    let written_as_text =
        stored.is_none_or(|t| t == FIELD_TYPE_RICH_TEXT) || source == Some(FIELD_TYPE_RICH_TEXT);
    let mut entries: Vec<(String, In)> = Vec::new();
    for (key, value) in cell.iter(txn) {
        match key {
            "last_modified" | "created_at" => continue,
            "source_field_type" if !written_as_text => continue,
            "field_type" | "source_field_type" => {
                let copied = number_in(Some(value.clone()))
                    .map_or_else(|| copy_of(&value, txn), |n| In::from(Any::from(n)));
                entries.push((key.to_string(), copied));
            }
            _ => entries.push((key.to_string(), copy_of(&value, txn))),
        }
    }
    entries.push(("last_modified".into(), In::from(now)));
    entries.push(("created_at".into(), In::from(now)));
    MapPrelim::from_iter(entries)
}

pub struct RowCopy<'a> {
    pub source: &'a Doc,
    pub source_id: &'a str,
    pub new_id: &'a str,
    pub database_id: &'a str,
    pub field_types: &'a [(String, i64)],
    pub uid: Option<&'a str>,
    pub has_document: bool,
}

pub fn copy_row(copy: &RowCopy<'_>) -> Result<Doc> {
    let source_row = row_map(copy.source, copy.source_id)?;
    let look = row_look(copy.source, copy.source_id);
    let now = now_unix().to_string();
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let txn = copy.source.transact();
    let mut out = doc.transact_mut();
    let meta = root.insert(&mut out, "meta", MapPrelim::default());
    let row = root.insert(&mut out, "data", MapPrelim::default());
    row.insert(&mut out, "id", copy.new_id);
    row.insert(&mut out, "database_id", copy.database_id);
    row.insert(&mut out, "visibility", true);
    row.insert(&mut out, "height", In::from(Any::from(NEW_ROW_HEIGHT)));
    row.insert(&mut out, "created_at", now.as_str());
    row.insert(&mut out, "last_modified", now.as_str());
    if let Some(uid) = copy.uid {
        row.insert(&mut out, "created_by", uid);
        row.insert(&mut out, "last_edited_by", uid);
    }
    let cells = row.insert(&mut out, "cells", MapPrelim::default());
    if let Some(Out::YMap(source_cells)) = source_row.get(&txn, "cells") {
        for (field_id, cell) in source_cells.iter(&txn) {
            let Some((_, field_type)) = copy.field_types.iter().find(|(id, _)| id == field_id)
            else {
                continue;
            };
            if matches!(
                *field_type,
                FIELD_TYPE_CREATED_BY | FIELD_TYPE_LAST_EDITED_BY
            ) {
                continue;
            }
            if let Out::YMap(cell) = cell {
                cells.insert(&mut out, field_id, copied_cell(&cell, &txn, &now));
            }
        }
    }
    let key = |name: &str| row_meta_key(copy.new_id, name);
    meta.insert(&mut out, key(META_DOCUMENT_EMPTY), !copy.has_document);
    if let Some(icon) = &look.icon {
        meta.insert(&mut out, key(META_ICON), icon.as_str());
    }
    if let Some(cover) = &look.cover {
        meta.insert(&mut out, key(META_COVER), cover.to_string());
    }
    out.commit();
    drop(out);
    drop(txn);
    Ok(doc)
}

pub fn creation_bytes(doc: &Doc) -> Vec<u8> {
    let txn = doc.transact();
    let vector = txn.state_vector().encode_v1();
    let state = txn.encode_state_as_update_v1(&StateVector::default());
    let mut bytes = Vec::with_capacity(17 + vector.len() + state.len());
    bytes.extend_from_slice(&(vector.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&vector);
    bytes.extend_from_slice(&(state.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&state);
    bytes.push(0);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn database(orders: &[(&str, &[&str])]) -> Doc {
        let doc = Doc::new();
        let root = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        for (view_id, rows) in orders {
            let view = views.insert(&mut txn, *view_id, MapPrelim::default());
            let entries: Vec<In> = rows
                .iter()
                .map(|id| {
                    let entry: Any =
                        serde_json::from_value(json!({"id": id, "height": 36})).expect("an entry");
                    In::from(entry)
                })
                .collect();
            view.insert(&mut txn, "row_orders", ArrayPrelim::from(entries));
        }
        txn.commit();
        drop(txn);
        doc
    }

    fn order(doc: &Doc, view_id: &str) -> Vec<String> {
        let root = doc.get_or_insert_map("data");
        let txn = doc.transact();
        let (_, view) = views_by_id(&root, &txn, "DB")
            .expect("views")
            .into_iter()
            .find(|(id, _)| id == view_id)
            .expect("the view");
        let orders = orders_of(&view, &txn).expect("row orders");
        orders
            .iter(&txn)
            .filter_map(|out| match out {
                Out::Any(Any::Map(entry)) => match entry.get("id") {
                    Some(Any::String(id)) => Some(id.to_string()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_move_changes_the_order_of_one_view_only() {
        let doc = database(&[("v1", &["A", "B", "C", "D"]), ("v2", &["A", "B", "C", "D"])]);
        let spot = Spot::Before("A".into());
        let placed = place_row(&doc, "DB", "C", &spot, InViews::One("v1")).expect("a move");
        assert_eq!(placed, ["v1"]);
        assert_eq!(order(&doc, "v1"), ["C", "A", "B", "D"]);
        assert_eq!(order(&doc, "v2"), ["A", "B", "C", "D"]);
        let spot = Spot::After("D".into());
        place_row(&doc, "DB", "C", &spot, InViews::One("v1")).expect("a move");
        assert_eq!(order(&doc, "v1"), ["A", "B", "D", "C"]);
        let spot = Spot::After("A".into());
        place_row(&doc, "DB", "D", &spot, InViews::One("v1")).expect("a move");
        assert_eq!(order(&doc, "v1"), ["A", "D", "B", "C"]);
    }

    #[test]
    fn a_new_row_goes_next_to_its_anchor_in_every_view_that_has_the_anchor() {
        let doc = database(&[
            ("v1", &["A", "B", "N"]),
            ("v2", &["B", "A", "N"]),
            ("v3", &["N"]),
        ]);
        let spot = Spot::Before("B".into());
        let mut placed =
            place_row(&doc, "DB", "N", &spot, InViews::AllWithTheAnchor).expect("a place");
        placed.sort();
        assert_eq!(placed, ["v1", "v2"]);
        assert_eq!(order(&doc, "v1"), ["A", "N", "B"]);
        assert_eq!(order(&doc, "v2"), ["N", "B", "A"]);
        assert_eq!(order(&doc, "v3"), ["N"]);
    }

    #[test]
    fn a_move_names_the_row_that_is_not_in_the_view() {
        let doc = database(&[("v1", &["A", "B"])]);
        let spot = Spot::After("Z".into());
        let refused = place_row(&doc, "DB", "A", &spot, InViews::One("v1")).unwrap_err();
        assert!(
            refused.to_string().contains("Row Z is not in view v1"),
            "{refused}"
        );
        let spot = Spot::After("A".into());
        assert!(place_row(&doc, "DB", "A", &spot, InViews::One("v1")).is_err());
        assert!(place_row(
            &doc,
            "DB",
            "A",
            &Spot::After("B".into()),
            InViews::One("v9")
        )
        .is_err());
    }

    #[test]
    fn the_meta_keys_are_the_ones_the_web_app_uses() {
        let row = "65570dc6-cfed-493d-9d5e-a2c54688477f";
        assert_eq!(
            row_meta_key(row, META_ICON),
            "21d1af2b-f224-5423-9d0e-081a627ef204"
        );
        assert_eq!(
            row_meta_key(row, META_COVER),
            "f21fd866-40b8-56ae-92df-a774bce973d6"
        );
    }

    fn row(id: &str) -> Doc {
        let doc = Doc::new();
        let root = doc.get_or_insert_map("data");
        let mut txn = doc.transact_mut();
        let row = root.insert(&mut txn, "data", MapPrelim::default());
        row.insert(&mut txn, "id", id);
        row.insert(&mut txn, "last_modified", "100");
        let cells = row.insert(&mut txn, "cells", MapPrelim::default());
        cells.insert(
            &mut txn,
            "name",
            MapPrelim::from([
                ("data", In::from("Apple")),
                ("field_type", In::from(Any::from(0))),
                ("last_modified", In::from("100")),
            ]),
        );
        cells.insert(
            &mut txn,
            "links",
            MapPrelim::from([
                (
                    "data",
                    In::from(ArrayPrelim::from([In::from("r1"), In::from("r2")])),
                ),
                ("field_type", In::from("10")),
                ("source_field_type", In::from(Any::from(3))),
            ]),
        );
        cells.insert(
            &mut txn,
            "who",
            MapPrelim::from([
                ("data", In::from("1")),
                ("field_type", In::from(Any::from(17))),
            ]),
        );
        txn.commit();
        drop(txn);
        doc
    }

    #[test]
    fn an_icon_and_a_cover_are_set_read_and_removed() {
        let id = "65570dc6-cfed-493d-9d5e-a2c54688477f";
        let doc = row(id);
        assert_eq!(row_look(&doc, id), RowLook::default());
        assert!(set_row_meta(&doc, id, META_ICON, "🍎").expect("an icon"));
        assert!(!set_row_meta(&doc, id, META_ICON, "🍎").expect("the same icon"));
        let cover = json!({"cover_type": 0, "data": "appflowy_them_color_tint1", "offset": 0});
        set_row_meta(&doc, id, META_COVER, &cover.to_string()).expect("a cover");
        let look = row_look(&doc, id);
        assert_eq!(look.icon.as_deref(), Some("🍎"));
        assert_eq!(look.cover, Some(cover));
        set_row_meta(&doc, id, META_ICON, "").expect("no icon");
        assert_eq!(row_look(&doc, id).icon, None);
        assert!(!set_row_meta(&doc, id, META_DOCUMENT_EMPTY, "").expect("nothing to remove"));
    }

    #[test]
    fn a_copy_keeps_the_cells_and_the_look_but_not_who_made_it() {
        let source_id = "65570dc6-cfed-493d-9d5e-a2c54688477f";
        let new_id = "ac6a784e-bda4-433a-8591-ae606469ab99";
        let source = row(source_id);
        set_row_meta(&source, source_id, META_ICON, "🍎").expect("an icon");
        let types = [
            ("name".to_string(), 0),
            ("links".to_string(), 10),
            ("who".to_string(), 17),
        ];
        let copy = copy_row(&RowCopy {
            source: &source,
            source_id,
            new_id,
            database_id: "DB",
            field_types: &types,
            uid: Some("7"),
            has_document: true,
        })
        .expect("a copy");
        let data = crate::collab_fields::row_json(&copy, new_id).expect("a row");
        assert_eq!(data["id"], json!(new_id));
        assert_eq!(data["created_by"], json!("7"));
        assert_eq!(data["cells"]["name"]["data"], json!("Apple"));
        assert_eq!(data["cells"]["links"]["data"], json!(["r1", "r2"]));
        assert_eq!(data["cells"]["links"]["field_type"].as_f64(), Some(10.0));
        assert!(data["cells"]["links"].get("source_field_type").is_none());
        assert!(data["cells"].get("who").is_none());
        let look = row_look(&copy, new_id);
        assert_eq!(look.icon.as_deref(), Some("🍎"));
        assert_eq!(look.document_empty, Some(false));
    }

    #[test]
    fn the_creation_bytes_carry_the_lengths_of_their_parts() {
        let doc = row("R");
        let bytes = creation_bytes(&doc);
        let vector = u64::from_le_bytes(bytes[..8].try_into().expect("8 bytes")) as usize;
        let state_at = 8 + vector;
        let state =
            u64::from_le_bytes(bytes[state_at..state_at + 8].try_into().expect("8 bytes")) as usize;
        assert_eq!(bytes.len(), 17 + vector + state);
        assert_eq!(bytes.last(), Some(&0));
    }
}
