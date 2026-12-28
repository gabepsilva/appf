use appf_core::collab_doc::COLLAB_TYPE_DOCUMENT;
use appf_core::collab_edit::{fetch_collab_doc, push_web_update};
use appf_core::ctx::find_view;
use appf_core::output::str_field;
use appf_core::page_lock::PageLock;
use appf_core::{Ctx, Error, Result};
use serde_json::{json, Map, Value};
use yrs::{Any, Doc, Map as _, MapRef, Out, ReadTxn, StateVector, Transact};

use crate::cmds::items;

const DOCUMENT_LAYOUT: i64 = 0;

pub struct BlockTabs {
    pub page: String,
    pub block: String,
    pub ids: Vec<String>,
    pub parent: String,
    doc: Doc,
    since: StateVector,
    _lock: Option<PageLock>,
}

fn flag(node: &Value, key: &str) -> bool {
    node.get("extra")
        .and_then(|extra| extra.get(key))
        .and_then(Value::as_bool)
        == Some(true)
}

fn database_of(node: &Value) -> Option<&str> {
    node.get("extra")?.get("database_id")?.as_str()
}

fn parent_of<'a>(tree: &'a Value, node: &Value) -> Option<&'a Value> {
    find_view(tree, str_field(node, "parent_view_id", ""))
}

fn first_child(node: &Value) -> Option<&str> {
    items(node.get("children").unwrap_or(&Value::Null))
        .first()
        .map(|child| str_field(child, "view_id", ""))
        .filter(|id| !id.is_empty())
}

pub fn view_in_a_document<'a>(tree: &'a Value, named: &'a str) -> Option<(&'a str, &'a str)> {
    let node = find_view(tree, named)?;
    if !flag(node, "embedded") {
        return None;
    }
    let view = if flag(node, "is_database_container") {
        first_child(node)?
    } else {
        named
    };
    let mut above = parent_of(tree, find_view(tree, view)?)?;
    while above.get("layout").and_then(Value::as_i64) != Some(DOCUMENT_LAYOUT) {
        above = parent_of(tree, above)?;
    }
    let page = str_field(above, "view_id", "");
    (page != str_field(tree, "view_id", "")).then_some((page, view))
}

pub fn listed_tabs(data: &Value) -> Vec<String> {
    let listed: Vec<String> = data
        .get("view_ids")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if !listed.is_empty() {
        return listed;
    }
    data.get("view_id")
        .and_then(Value::as_str)
        .map(|id| vec![id.to_string()])
        .unwrap_or_default()
}

fn has_only_one_view_id(data: &Value) -> bool {
    data.get("view_id").and_then(Value::as_str).is_some() && data.get("view_ids").is_none()
}

pub fn older_tabs(tree: &Value, primary: &str, database_id: &str) -> Vec<String> {
    let mut ids = vec![primary.to_string()];
    let Some(node) = find_view(tree, primary) else {
        return ids;
    };
    for child in items(node.get("children").unwrap_or(&Value::Null)) {
        let id = str_field(child, "view_id", "");
        let same_database = database_of(child).is_none_or(|db| db == database_id);
        if !id.is_empty() && same_database && !flag(child, "is_database_container") {
            ids.push(id.to_string());
        }
    }
    ids
}

pub fn data_with_tabs(mut data: Map<String, Value>, ids: &[String]) -> Map<String, Value> {
    data.insert("view_ids".into(), json!(ids));
    if let Some(first) = ids.first() {
        data.insert("view_id".into(), json!(first));
    }
    data
}

fn blocks_of(doc: &Doc) -> Option<MapRef> {
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let Some(Out::YMap(document)) = data.get(&txn, "document") else {
        return None;
    };
    match document.get(&txn, "blocks") {
        Some(Out::YMap(blocks)) => Some(blocks),
        _ => None,
    }
}

fn block_data(block: &MapRef, txn: &impl ReadTxn) -> Option<Value> {
    match block.get(txn, "data") {
        Some(Out::Any(Any::String(raw))) => serde_json::from_str(&raw).ok(),
        _ => None,
    }
}

impl BlockTabs {
    pub async fn find(
        ctx: &Ctx,
        ws: &str,
        tree: &Value,
        named: &str,
        database_id: &str,
        to_change: bool,
    ) -> Result<Option<BlockTabs>> {
        let Some((page, view)) = view_in_a_document(tree, named) else {
            return Ok(None);
        };
        let lock = match to_change {
            true => {
                let lock = ctx.lock_page(page).await?;
                ctx.forget_folder_tree();
                lock
            }
            false => None,
        };
        let doc = fetch_collab_doc(&ctx.client, ws, page, COLLAB_TYPE_DOCUMENT).await?;
        let since = doc.transact().state_vector();
        let Some(blocks) = blocks_of(&doc) else {
            return Ok(None);
        };
        let found = {
            let txn = doc.transact();
            blocks.iter(&txn).find_map(|(id, out)| {
                let Out::YMap(block) = out else {
                    return None;
                };
                let data = block_data(&block, &txn)?;
                if data.get("database_id").and_then(Value::as_str) != Some(database_id) {
                    return None;
                }
                let ids = match (has_only_one_view_id(&data), listed_tabs(&data).first()) {
                    (true, Some(primary)) => older_tabs(tree, primary, database_id),
                    _ => listed_tabs(&data),
                };
                ids.iter()
                    .any(|tab| tab == view)
                    .then(|| (id.to_string(), ids))
            })
        };
        let Some((block, ids)) = found else {
            return Ok(None);
        };
        let parent = find_view(tree, &ids[0])
            .map(|node| str_field(node, "parent_view_id", "").to_string())
            .unwrap_or_else(|| page.to_string());
        Ok(Some(BlockTabs {
            page: page.to_string(),
            block,
            ids,
            parent,
            doc,
            since,
            _lock: lock,
        }))
    }

    pub async fn save(&self, ctx: &Ctx, ws: &str, ids: &[String]) -> Result<()> {
        let blocks = blocks_of(&self.doc)
            .ok_or_else(|| Error::Other(format!("Page {} has no blocks.", self.page)))?;
        {
            let mut txn = self.doc.transact_mut();
            let Some(Out::YMap(block)) = blocks.get(&txn, &self.block) else {
                return Err(Error::Other(format!(
                    "Block {} is no longer in page {}.",
                    self.block, self.page
                )));
            };
            let data = match block_data(&block, &txn) {
                Some(Value::Object(map)) => map,
                _ => Map::new(),
            };
            let changed = Value::Object(data_with_tabs(data, ids)).to_string();
            block.insert(&mut txn, "data", changed);
        }
        push_web_update(
            &ctx.client,
            ws,
            &self.page,
            COLLAB_TYPE_DOCUMENT,
            &self.doc,
            &self.since,
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, layout: i64, extra: Value, children: Vec<Value>) -> Value {
        json!({"view_id": id, "layout": layout, "extra": extra, "children": children})
    }

    fn with_parents(mut node: Value, parent: &str) -> Value {
        let id = str_field(&node, "view_id", "").to_string();
        node["parent_view_id"] = json!(parent);
        let children: Vec<Value> = items(&node["children"])
            .iter()
            .cloned()
            .map(|child| with_parents(child, &id))
            .collect();
        node["children"] = json!(children);
        node
    }

    #[test]
    fn a_grid_shared_with_a_guest_stands_in_the_workspace_and_not_in_a_document() {
        let tab = json!({"database_id": "db", "embedded": true});
        let container = json!({"database_id": "db", "is_database_container": true});
        let shared = node("box", 1, container, vec![node("grid", 1, tab, vec![])]);
        let tree = with_parents(node("ws", DOCUMENT_LAYOUT, json!({}), vec![shared]), "");
        assert_eq!(view_in_a_document(&tree, "grid"), None);
    }

    fn tree() -> Value {
        let embedded = json!({"database_id": "db", "embedded": true});
        let container =
            json!({"database_id": "db", "embedded": true, "is_database_container": true});
        let inline = node(
            "box",
            1,
            container,
            vec![
                node("grid", 1, embedded.clone(), vec![]),
                node("board", 2, embedded.clone(), vec![]),
            ],
        );
        let linked = node("linked", 2, embedded, vec![]);
        let page = node("page", DOCUMENT_LAYOUT, json!({}), vec![inline, linked]);
        let sidebar = node("sidebar", 1, json!({"database_id": "db"}), vec![]);
        with_parents(
            node("space", DOCUMENT_LAYOUT, json!({}), vec![page, sidebar]),
            "ws",
        )
    }

    #[test]
    fn a_view_of_a_database_inside_a_page_names_that_page() {
        let tree = tree();
        assert_eq!(view_in_a_document(&tree, "board"), Some(("page", "board")));
        assert_eq!(view_in_a_document(&tree, "box"), Some(("page", "grid")));
        assert_eq!(
            view_in_a_document(&tree, "linked"),
            Some(("page", "linked"))
        );
        assert_eq!(view_in_a_document(&tree, "sidebar"), None);
        assert_eq!(view_in_a_document(&tree, "missing"), None);
    }

    #[test]
    fn the_tabs_of_a_block_are_its_view_ids_or_its_one_view_id() {
        let both = json!({"view_id": "a", "view_ids": ["a", "b"]});
        assert_eq!(listed_tabs(&both), ["a", "b"]);
        let empty_list = json!({"view_id": "a", "view_ids": []});
        assert_eq!(listed_tabs(&empty_list), ["a"]);
        assert!(listed_tabs(&json!({})).is_empty());
        assert!(has_only_one_view_id(&json!({"view_id": "a"})));
        assert!(!has_only_one_view_id(&both));
    }

    #[test]
    fn an_older_block_has_the_views_under_its_view_as_more_tabs() {
        let embedded = json!({"database_id": "db", "embedded": true});
        let other = json!({"database_id": "other"});
        let tree = with_parents(
            node(
                "first",
                1,
                embedded.clone(),
                vec![
                    node("second", 2, embedded, vec![]),
                    node("foreign", 1, other, vec![]),
                ],
            ),
            "page",
        );
        assert_eq!(older_tabs(&tree, "first", "db"), ["first", "second"]);
    }

    #[test]
    fn new_tabs_go_into_view_ids_and_the_first_is_the_view_id() {
        let mut data = Map::new();
        data.insert("database_id".into(), json!("db"));
        data.insert("view_id".into(), json!("a"));
        let ids = ["b".to_string(), "a".to_string()];
        let changed = Value::Object(data_with_tabs(data, &ids));
        assert_eq!(
            changed,
            json!({"database_id": "db", "view_id": "b", "view_ids": ["b", "a"]})
        );
    }
}
