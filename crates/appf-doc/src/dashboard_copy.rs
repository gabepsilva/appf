use std::collections::{HashMap, VecDeque};

use appf_core::collab_dashboard::{
    copy_dashboard_setting, copy_view_configuration, dashboard_widgets, database_view,
    remap_dashboard_widgets, set_dashboard_owner,
};
use appf_core::collab_edit::{
    fetch_collab_doc, push_web_update, seed_dashboard, COLLAB_TYPE_DATABASE,
};
use appf_core::ctx::find_view;
use appf_core::output::str_field;
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};
use tokio::time::Instant;
use uuid::Uuid;
use yrs::{Doc, ReadTxn, StateVector, Transact};

use crate::database::{delay_before_repeat, is_retry_later};
use crate::slash::Made;

const DASHBOARD_IN_DATABASE: i64 = 9;
const CHART_IN_FOLDER: i64 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Placement {
    pub parent: String,
    pub prev: Option<String>,
    pub embedded: bool,
}

struct PlannedCopy {
    source: String,
    database: String,
    layout: i64,
    name: String,
    placement: Placement,
    owner_source: String,
    is_dashboard: bool,
}

struct MadeCopy {
    source: String,
    copy: String,
    owner: String,
}

fn folder_layout(in_database: i64) -> Option<i64> {
    Some(match in_database {
        0 => 1,
        1 => 2,
        2 => 3,
        3 => 5,
        4 => 6,
        5 => 7,
        6 => 8,
        7 => 9,
        8 => 10,
        9 => 11,
        _ => return None,
    })
}

fn extra_flag(view: &Value, key: &str) -> bool {
    view.pointer(&format!("/extra/{key}"))
        .and_then(Value::as_bool)
        == Some(true)
}

fn children(view: &Value) -> &[Value] {
    view.get("children")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn last_child(view: &Value) -> Option<String> {
    children(view)
        .last()
        .map(|child| str_field(child, "view_id", "").to_string())
        .filter(|id| !id.is_empty())
}

pub(crate) fn placement(tree: &Value, anchor: &str) -> Option<Placement> {
    let current = find_view(tree, anchor)?;
    let embedded = extra_flag(current, "embedded");
    let is_container = extra_flag(current, "is_database_container");
    if is_container && !(embedded && children(current).is_empty()) {
        return Some(Placement {
            parent: anchor.to_string(),
            prev: last_child(current),
            embedded,
        });
    }
    let parent_id = str_field(current, "parent_view_id", "");
    let parent = (!parent_id.is_empty())
        .then(|| find_view(tree, parent_id))
        .flatten();
    let Some(parent) = parent else {
        return Some(Placement {
            parent: anchor.to_string(),
            prev: last_child(current),
            embedded,
        });
    };
    if extra_flag(parent, "is_database_container") {
        return Some(Placement {
            parent: parent_id.to_string(),
            prev: last_child(parent),
            embedded: extra_flag(parent, "embedded"),
        });
    }
    if embedded {
        return Some(Placement {
            parent: parent_id.to_string(),
            prev: last_child(parent).or_else(|| Some(anchor.to_string())),
            embedded,
        });
    }
    Some(Placement {
        parent: anchor.to_string(),
        prev: last_child(current),
        embedded,
    })
}

fn folder_owner(node: Option<&Value>) -> Option<String> {
    node?
        .pointer("/extra/dashboard_owner")
        .and_then(Value::as_str)
        .filter(|owner| !owner.is_empty())
        .map(str::to_string)
}

struct Databases<'a> {
    ctx: &'a Ctx,
    ws: &'a str,
    docs: HashMap<String, Doc>,
}

impl Databases<'_> {
    async fn get(&mut self, database: &str) -> Result<&Doc> {
        if !self.docs.contains_key(database) {
            let doc =
                fetch_collab_doc(&self.ctx.client, self.ws, database, COLLAB_TYPE_DATABASE).await?;
            self.docs.insert(database.to_string(), doc);
        }
        Ok(&self.docs[database])
    }
}

async fn plan(
    ctx: &Ctx,
    ws: &str,
    tree: &Value,
    database: &str,
    source: &str,
) -> Result<Vec<PlannedCopy>> {
    let mut databases = Databases {
        ctx,
        ws,
        docs: HashMap::new(),
    };
    let mut planned = Vec::new();
    let mut dashboards = VecDeque::from([(source.to_string(), database.to_string())]);
    while let Some((dashboard, its_database)) = dashboards.pop_front() {
        let widgets = dashboard_widgets(databases.get(&its_database).await?, &dashboard);
        for widget in widgets {
            let widget_database = match widget.database_id.as_str() {
                "" => its_database.clone(),
                id => id.to_string(),
            };
            let node = find_view(tree, &widget.view_id);
            let stored = database_view(databases.get(&widget_database).await?, &widget.view_id);
            let owner = folder_owner(node).or_else(|| {
                stored
                    .as_ref()
                    .and_then(|view| view.dashboard_owner.clone())
            });
            if owner.as_deref() != Some(dashboard.as_str()) {
                continue;
            }
            let not_copied = |why: &str| {
                Error::Other(format!(
                    "The dashboard cannot be copied: the view {} of one of its widgets {why}. Nothing was copied.",
                    widget.view_id
                ))
            };
            let stored = stored.ok_or_else(|| not_copied("is not in its database"))?;
            let layout = stored
                .layout
                .and_then(folder_layout)
                .ok_or_else(|| not_copied("has a layout that appf does not know"))?;
            let placement = placement(tree, &widget.view_id)
                .ok_or_else(|| not_copied("is not in the folder that appf reads"))?;
            let name = node
                .map(|node| str_field(node, "name", "").to_string())
                .filter(|name| !name.is_empty())
                .unwrap_or(stored.name);
            let is_dashboard = stored.layout == Some(DASHBOARD_IN_DATABASE);
            if is_dashboard {
                dashboards.push_back((widget.view_id.clone(), widget_database.clone()));
            }
            planned.push(PlannedCopy {
                source: widget.view_id,
                database: widget_database,
                layout,
                name,
                placement,
                owner_source: dashboard.clone(),
                is_dashboard,
            });
        }
    }
    Ok(planned)
}

async fn create_copy(ctx: &Ctx, ws: &str, planned: &PlannedCopy) -> Result<String> {
    let mut body = json!({
        "parent_view_id": planned.placement.parent,
        "database_id": planned.database,
        "layout": planned.layout,
        "name": planned.name,
        "embedded": planned.placement.embedded,
    });
    if let Some(map) = body.as_object_mut() {
        if let Some(prev) = &planned.placement.prev {
            map.insert("prev_view_id".into(), json!(prev));
        }
        if planned.layout == CHART_IN_FOLDER {
            map.insert("view_id".into(), json!(Uuid::new_v4().to_string()));
        }
    }
    let path = format!(
        "/api/workspace/{ws}/page-view/{}/database-view",
        planned.source
    );
    let started = Instant::now();
    let mut refusals = 0;
    loop {
        match ctx.send(Method::POST, &path, Some(body.clone())).await {
            Ok(answer) => {
                return match answer.get("view_id").and_then(Value::as_str) {
                    Some(id) if !id.is_empty() => Ok(id.to_string()),
                    _ => Err(Error::Other(format!(
                        "The server's answer for the copy of the view {} has no view_id.",
                        planned.source
                    ))),
                }
            }
            Err(error) if is_retry_later(&error) => {
                refusals += 1;
                match delay_before_repeat(refusals, started.elapsed()) {
                    Some(delay) => tokio::time::sleep(delay).await,
                    None => return Err(error),
                }
            }
            Err(error) => return Err(error),
        }
    }
}

async fn mark_owner_in_folder(ctx: &Ctx, ws: &str, tree: &Value, made: &MadeCopy) -> Result<()> {
    let node = find_view(tree, &made.copy);
    let mut extra = node
        .and_then(|node| node.get("extra"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    extra.insert("dashboard_owner".into(), json!(made.owner));
    let mut body = json!({
        "name": node.map_or("", |node| str_field(node, "name", "")),
        "extra": extra,
    });
    if let (Some(icon), Some(map)) = (
        node.and_then(|node| node.get("icon"))
            .filter(|icon| !icon.is_null()),
        body.as_object_mut(),
    ) {
        map.insert("icon".into(), icon.clone());
    }
    ctx.send(
        Method::PATCH,
        &format!("/api/workspace/{ws}/page-view/{}", made.copy),
        Some(body),
    )
    .await?;
    Ok(())
}

pub(crate) async fn copy_dashboard(
    ctx: &Ctx,
    ws: &str,
    database: &str,
    source: &str,
    target: &str,
    made: &mut Made,
) -> Result<()> {
    let tree = ctx.folder_tree(ws).await?;
    let planned = plan(ctx, ws, &tree, database, source).await?;
    let mut copy_of: HashMap<String, String> =
        HashMap::from([(source.to_string(), target.to_string())]);
    let mut copies = Vec::new();
    for planned in &planned {
        let copy = create_copy(ctx, ws, planned).await?;
        made.pages_to_trash.push(copy.clone());
        copy_of.insert(planned.source.clone(), copy.clone());
        copies.push((planned, copy));
    }
    let mut docs: HashMap<String, (Doc, StateVector)> = HashMap::new();
    let wanted = std::iter::once(database).chain(copies.iter().map(|(p, _)| p.database.as_str()));
    for id in wanted {
        if !docs.contains_key(id) {
            let doc = fetch_collab_doc(&ctx.client, ws, id, COLLAB_TYPE_DATABASE).await?;
            let before = doc.transact().state_vector();
            docs.insert(id.to_string(), (doc, before));
        }
    }
    let host = &docs[database].0;
    if !copy_dashboard_setting(host, source, target)? {
        seed_dashboard(host, database, target)?;
    }
    let mut made_copies = Vec::new();
    for (planned, copy) in &copies {
        let doc = &docs[&planned.database].0;
        let owner = copy_of[&planned.owner_source].clone();
        copy_view_configuration(doc, &planned.source, copy)?;
        set_dashboard_owner(doc, copy, &owner)?;
        made_copies.push(MadeCopy {
            source: planned.source.clone(),
            copy: copy.clone(),
            owner,
        });
    }
    let mut dashboards = vec![(target.to_string(), database.to_string())];
    dashboards.extend(
        copies
            .iter()
            .filter(|(planned, _)| planned.is_dashboard)
            .map(|(planned, copy)| (copy.clone(), planned.database.clone())),
    );
    for (dashboard, its_database) in &dashboards {
        let own: HashMap<String, String> = made_copies
            .iter()
            .filter(|made| made.owner == *dashboard)
            .map(|made| (made.source.clone(), made.copy.clone()))
            .collect();
        remap_dashboard_widgets(&docs[its_database].0, dashboard, &own)?;
    }
    for (id, (doc, before)) in &docs {
        let changed = doc.transact().state_vector() != *before;
        if changed {
            push_web_update(&ctx.client, ws, id, COLLAB_TYPE_DATABASE, doc, before).await?;
        }
    }
    if made_copies.is_empty() {
        return Ok(());
    }
    let tree = ctx.folder_tree(ws).await?;
    for made_copy in &made_copies {
        mark_owner_in_folder(ctx, ws, &tree, made_copy).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> Value {
        let embedded = json!({"database_id": "db", "embedded": true});
        json!({"view_id": "root", "children": [
            {"view_id": "page", "parent_view_id": "root", "children": [
                {"view_id": "chart", "parent_view_id": "page", "extra": embedded, "children": []},
                {"view_id": "table", "parent_view_id": "page", "extra": embedded, "children": []},
            ]},
            {"view_id": "standalone", "parent_view_id": "root", "children": [
                {"view_id": "tab", "parent_view_id": "standalone", "children": []},
            ]},
        ]})
    }

    #[test]
    fn a_copy_of_a_view_embedded_in_a_page_goes_last_under_that_page() {
        assert_eq!(
            placement(&folder(), "chart"),
            Some(Placement {
                parent: "page".into(),
                prev: Some("table".into()),
                embedded: true,
            })
        );
    }

    #[test]
    fn a_copy_of_a_view_outside_any_page_or_container_goes_under_that_view() {
        assert_eq!(
            placement(&folder(), "standalone"),
            Some(Placement {
                parent: "standalone".into(),
                prev: Some("tab".into()),
                embedded: false,
            })
        );
        assert_eq!(placement(&folder(), "missing"), None);
    }
}
