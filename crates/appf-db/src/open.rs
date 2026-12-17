use appf_core::collab_edit::{
    fetch_collab_doc, push_web_update, COLLAB_TYPE_DATABASE, COLLAB_TYPE_DATABASE_ROW,
};
use appf_core::collab_fields::{
    change_row_cells, database_fields, database_views, CellChange, DatabaseField, DatabaseView,
};
use appf_core::ctx::is_uuid;
use appf_core::output::{str_field, term_safe_line};
use appf_core::{Ctx, Error, Result};
use futures::stream::{self, StreamExt, TryStreamExt};
use yrs::{Doc, ReadTxn, StateVector, Transact};

const ROWS_AT_ONCE: usize = 8;

pub struct OpenDatabase<'a> {
    pub ctx: &'a Ctx,
    pub ws: &'a str,
    pub id: String,
    pub doc: Doc,
    pub fields: Vec<DatabaseField>,
    pub views: Vec<DatabaseView>,
    since: StateVector,
}

impl<'a> OpenDatabase<'a> {
    pub async fn open(ctx: &'a Ctx, ws: &'a str, id: &str) -> Result<OpenDatabase<'a>> {
        let doc = fetch_collab_doc(&ctx.client, ws, id, COLLAB_TYPE_DATABASE).await?;
        let since = doc.transact().state_vector();
        Ok(OpenDatabase {
            ctx,
            ws,
            id: id.to_string(),
            fields: database_fields(&doc, id)?,
            views: database_views(&doc, id)?,
            doc,
            since,
        })
    }

    pub async fn save(&self) -> Result<usize> {
        push_web_update(
            &self.ctx.client,
            self.ws,
            &self.id,
            COLLAB_TYPE_DATABASE,
            &self.doc,
            &self.since,
        )
        .await
    }

    pub fn field(&self, token: &str) -> Result<&DatabaseField> {
        pick(&self.fields, token)
    }

    pub fn row_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        for id in self.views.iter().flat_map(|view| &view.row_ids) {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        ids
    }

    pub async fn view_named(&self, arg: &str) -> Result<&DatabaseView> {
        let trimmed = arg.trim_matches('/');
        let by_id = |id: &str| self.views.iter().find(|view| view.id == id);
        if let Some(view) = by_id(trimmed) {
            return Ok(view);
        }
        if trimmed != self.id {
            let node = self.ctx.resolve_path(self.ws, Some(arg)).await?;
            if let Some(view) = by_id(str_field(&node, "view_id", "")) {
                return Ok(view);
            }
            let children = node
                .get("children")
                .and_then(serde_json::Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let inside: Vec<&DatabaseView> = children
                .iter()
                .filter_map(|child| by_id(str_field(child, "view_id", "")))
                .collect();
            if let [only] = inside.as_slice() {
                return Ok(only);
            }
        }
        if let [only] = self.views.as_slice() {
            return Ok(only);
        }
        let listed: Vec<String> = self
            .views
            .iter()
            .map(|view| {
                format!(
                    "{} ({})",
                    term_safe_line(&format!("{:?}", view.name)),
                    view.id
                )
            })
            .collect();
        Err(Error::Validation(format!(
            "{} has {} views: {}. Give the path or the id of one of them.",
            if is_uuid(trimmed) {
                "This database".to_string()
            } else {
                format!("'{arg}'")
            },
            self.views.len(),
            listed.join(", ")
        )))
    }

    pub async fn change_cells(&self, changes: Vec<(String, Vec<CellChange>)>) -> Result<usize> {
        let done: Vec<usize> = stream::iter(changes)
            .map(|(row_id, cells)| async move {
                change_cells_of_row(self.ctx, self.ws, &self.id, &row_id, &cells).await
            })
            .buffer_unordered(ROWS_AT_ONCE)
            .try_collect()
            .await?;
        Ok(done.iter().filter(|count| **count > 0).count())
    }
}

pub async fn change_cells_of_row(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    row_id: &str,
    cells: &[CellChange],
) -> Result<usize> {
    let row = COLLAB_TYPE_DATABASE_ROW;
    let doc = fetch_collab_doc(&ctx.client, ws, row_id, row).await?;
    let since = doc.transact().state_vector();
    let changed = change_row_cells(&doc, db, row_id, cells)?;
    if changed > 0 {
        push_web_update(&ctx.client, ws, row_id, row, &doc, &since).await?;
    }
    Ok(changed)
}

pub fn pick<'f>(fields: &'f [DatabaseField], token: &str) -> Result<&'f DatabaseField> {
    if let Some(by_id) = fields.iter().find(|field| field.id == token) {
        return Ok(by_id);
    }
    let wanted = token.trim().to_lowercase();
    let named: Vec<&DatabaseField> = fields
        .iter()
        .filter(|field| field.name.trim().to_lowercase() == wanted)
        .collect();
    let quoted = |list: Vec<&String>| {
        list.iter()
            .map(|text| format!("{text:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match named.as_slice() {
        [one] => Ok(one),
        [] => Err(Error::Validation(format!(
            "No field {token:?} (fields: {}).",
            quoted(fields.iter().map(|field| &field.name).collect())
        ))),
        many => Err(Error::Validation(format!(
            "{} fields are named {token:?}. Give the field id instead: {}.",
            many.len(),
            quoted(many.iter().map(|field| &field.id).collect())
        ))),
    }
}
