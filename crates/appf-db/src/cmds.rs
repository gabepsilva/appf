//! The `db` commands. Ported from source project 1, `src/tools/database.rs`.

use appf_core::collab_edit::{self, CellField};
use appf_core::ctx::is_uuid;
use appf_core::output::{layout_name, print_json, print_table, str_field};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Map, Value};
use yrs::{ReadTxn, Transact};

use crate::cells::{cell_value, display_cell, normalize_fields, parse_cell_arg, short};
use crate::{CellArgs, DbCmd, FieldCmd, RowCmd, RowsArgs};

const CELL_WIDTH: usize = 40;

pub async fn run(ctx: &Ctx, cmd: DbCmd) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    match cmd {
        DbCmd::List => list(ctx, &ws).await,
        DbCmd::Fields(a) => {
            let db = resolve_database(ctx, &ws, &a.db).await?;
            fields(ctx, &ws, &db).await
        }
        DbCmd::Rows(a) => {
            let db = resolve_database(ctx, &ws, &a.db).await?;
            rows(ctx, &ws, &db, &a).await
        }
        DbCmd::Row(row) => match row {
            RowCmd::Get { db, row_id } => {
                let db = resolve_database(ctx, &ws, &db).await?;
                row_get(ctx, &ws, &db, &row_id).await
            }
            RowCmd::Add { db, cells, doc_file, doc } => {
                let db = resolve_database(ctx, &ws, &db).await?;
                let doc = read_doc(doc_file, doc)?;
                row_add(ctx, &ws, &db, None, &cells, doc).await
            }
            RowCmd::Upsert { db, key, cells, doc_file, doc } => {
                let db = resolve_database(ctx, &ws, &db).await?;
                let doc = read_doc(doc_file, doc)?;
                row_add(ctx, &ws, &db, Some(&key), &cells, doc).await
            }
            RowCmd::Set { db, row_id, cells } => {
                let db = resolve_database(ctx, &ws, &db).await?;
                row_set(ctx, &ws, &db, &row_id, &cells).await
            }
            RowCmd::Rm { db, row_ids } => {
                let db = resolve_database(ctx, &ws, &db).await?;
                row_rm(ctx, &ws, &db, &row_ids).await
            }
        },
        DbCmd::Field(FieldCmd::Add { db, name, field_type }) => {
            let db = resolve_database(ctx, &ws, &db).await?;
            field_add(ctx, &ws, &db, &name, &field_type).await
        }
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn read_doc(file: Option<std::path::PathBuf>, text: Option<String>) -> Result<Option<String>> {
    match file {
        Some(path) => std::fs::read_to_string(&path)
            .map(Some)
            .map_err(|e| Error::Other(format!("Cannot read {}: {e}", path.display()))),
        None => Ok(text),
    }
}

/// Database id from a database id, or the PATH / view id of one of its views.
pub async fn resolve_database(ctx: &Ctx, ws: &str, arg: &str) -> Result<String> {
    let list = ctx.get(&format!("/api/workspace/{ws}/database"), &[]).await?;
    let find = |token: &str| -> Option<String> {
        items(&list).iter().find_map(|db| {
            let id = str_field(db, "id", "");
            let by_id = id == token;
            let by_view = items(db.get("views").unwrap_or(&Value::Null))
                .iter()
                .any(|v| str_field(v, "view_id", "") == token);
            (by_id || by_view).then(|| id.to_string())
        })
    };
    let trimmed = arg.trim_matches('/');
    if is_uuid(trimmed) {
        // Unknown ids pass through: the server then says what is wrong.
        return Ok(find(trimmed).unwrap_or_else(|| trimmed.to_string()));
    }
    let node = ctx.resolve_path(ws, Some(arg)).await?;
    let view_id = str_field(&node, "view_id", "");
    // A database page holds its views as children; a page may also carry the
    // database id itself in `extra`.
    let from_extra = |n: &Value| {
        n.get("extra")
            .and_then(|e| e.get("database_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let from_children = || {
        items(node.get("children").unwrap_or(&Value::Null))
            .iter()
            .find_map(from_extra)
    };
    find(view_id).or_else(|| from_extra(&node)).or_else(from_children).ok_or_else(|| {
        Error::Other(format!(
            "'{arg}' is a {} and not a database view. Run `appf db list` to see the databases.",
            layout_name(&node)
        ))
    })
}

async fn list(ctx: &Ctx, ws: &str) -> Result<()> {
    let data = ctx.get(&format!("/api/workspace/{ws}/database"), &[]).await?;
    if ctx.json {
        print_json(&data);
        return Ok(());
    }
    if items(&data).is_empty() {
        println!("No databases in this workspace.");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = items(&data)
        .iter()
        .map(|db| {
            let views: Vec<String> = items(db.get("views").unwrap_or(&Value::Null))
                .iter()
                .map(|v| format!("{} ({})", str_field(v, "name", "?"), layout_name(v)))
                .collect();
            vec![str_field(db, "id", "?").to_string(), views.join(", ")]
        })
        .collect();
    print_table(&["DATABASE", "VIEWS"], &rows);
    Ok(())
}

async fn fetch_fields(ctx: &Ctx, ws: &str, db: &str) -> Result<(Value, Vec<CellField>)> {
    let raw = ctx.client.get_database_fields(ws, db).await?;
    let parsed = collab_edit::parse_fields(&normalize_fields(&raw));
    Ok((raw, parsed))
}

fn type_name(field: &Value) -> String {
    match field.get("field_type") {
        Some(Value::String(s)) => s.clone(),
        _ => match field.get("field_type_id").and_then(Value::as_i64) {
            Some(id) => format!("type {id}"),
            None => "?".into(),
        },
    }
}

async fn fields(ctx: &Ctx, ws: &str, db: &str) -> Result<()> {
    let (raw, _) = fetch_fields(ctx, ws, db).await?;
    if ctx.json {
        print_json(&raw);
        return Ok(());
    }
    let rows: Vec<Vec<String>> = items(&raw)
        .iter()
        .map(|f| {
            let primary = f.get("is_primary").and_then(Value::as_bool).unwrap_or(false);
            vec![
                str_field(f, "id", "?").to_string(),
                str_field(f, "name", "?").to_string(),
                type_name(f),
                if primary { "primary".into() } else { String::new() },
            ]
        })
        .collect();
    print_table(&["ID", "NAME", "TYPE", ""], &rows);
    Ok(())
}

/// Row details for these ids, in one list.
async fn details(ctx: &Ctx, ws: &str, db: &str, ids: &[String], with_doc: bool) -> Result<Vec<Value>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let data = ctx.client.get_database_row_details(ws, db, ids, Some(with_doc)).await?;
    Ok(items(&data).to_vec())
}

async fn rows(ctx: &Ctx, ws: &str, db: &str, a: &RowsArgs) -> Result<()> {
    let (raw_fields, _) = fetch_fields(ctx, ws, db).await?;
    let mut ids: Vec<String> = match &a.updated_after {
        Some(after) => {
            let data = ctx.client.get_database_row_ids_updated(ws, db, Some(after)).await?;
            items(&data).iter().map(|r| str_field(r, "row_id", "").to_string()).collect()
        }
        None => {
            let data = ctx.client.get_database_row_ids(ws, db).await?;
            items(&data).iter().map(|r| str_field(r, "id", "").to_string()).collect()
        }
    };
    ids.retain(|id| !id.is_empty());
    if let Some(limit) = a.limit {
        ids.truncate(limit);
    }
    let rows = details(ctx, ws, db, &ids, false).await?;
    if ctx.json {
        print_json(&Value::Array(rows));
        return Ok(());
    }
    if rows.is_empty() {
        println!("No rows.");
        return Ok(());
    }
    // The server lists fields in no fixed order: primary first, then by name.
    let mut sorted: Vec<&Value> = items(&raw_fields).iter().collect();
    sorted.sort_by_key(|f| {
        let primary = f.get("is_primary").and_then(Value::as_bool).unwrap_or(false);
        (!primary, str_field(f, "name", "").to_lowercase())
    });
    let names: Vec<&str> = sorted.iter().map(|f| str_field(f, "name", "?")).collect();
    let mut headers = vec!["ROW"];
    headers.extend(names.iter().copied());
    let table: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let mut line = vec![str_field(row, "id", "?").to_string()];
            for name in &names {
                let cell = row.get("cells").and_then(|c| c.get(*name)).unwrap_or(&Value::Null);
                line.push(short(&display_cell(cell), CELL_WIDTH));
            }
            line
        })
        .collect();
    print_table(&headers, &table);
    println!("{} row(s)", table.len());
    Ok(())
}

async fn row_get(ctx: &Ctx, ws: &str, db: &str, row_id: &str) -> Result<()> {
    let found = details(ctx, ws, db, &[row_id.to_string()], true).await?;
    let Some(row) = found.first() else {
        return Err(Error::Other(format!("Row {row_id} was not found in database {db}.")));
    };
    if ctx.json {
        print_json(row);
        return Ok(());
    }
    println!("row {}", str_field(row, "id", row_id));
    if let Some(cells) = row.get("cells").and_then(Value::as_object) {
        let table: Vec<Vec<String>> =
            cells.iter().map(|(k, v)| vec![k.clone(), display_cell(v)]).collect();
        print_table(&["FIELD", "VALUE"], &table);
    }
    if let Some(doc) = row.get("doc").and_then(Value::as_str).filter(|d| !d.is_empty()) {
        println!("\ndocument:\n{doc}");
    }
    Ok(())
}

/// The `cells` object for the create call: keyed by field name.
fn cells_by_name(fields: &[CellField], args: &CellArgs) -> Result<Map<String, Value>> {
    let mut cells = Map::new();
    for arg in &args.cell {
        let (key, raw) = parse_cell_arg(arg)?;
        let field = collab_edit::field_for(fields, &key)?;
        cells.insert(field.name.clone(), cell_value(field, &raw)?);
    }
    Ok(cells)
}

fn id_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

async fn row_add(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    key: Option<&str>,
    args: &CellArgs,
    doc: Option<String>,
) -> Result<()> {
    let (_, fields) = fetch_fields(ctx, ws, db).await?;
    let cells = Value::Object(cells_by_name(&fields, args)?);
    let doc = doc.filter(|d| !d.is_empty());
    let initialized = doc.is_some();
    let answer = match key {
        None => ctx.client.create_database_row(ws, db, Some(cells), doc).await?,
        Some(key) => ctx.client.upsert_database_row(ws, db, key, Some(cells), doc).await?,
    };
    let id = id_text(&answer);
    if ctx.json {
        print_json(&json!({"id": id, "document_initialized": initialized}));
    } else {
        println!("{} row {id}", if key.is_some() { "Upserted" } else { "Created" });
    }
    Ok(())
}

async fn row_set(ctx: &Ctx, ws: &str, db: &str, row_id: &str, args: &CellArgs) -> Result<()> {
    if args.cell.is_empty() {
        return Err(Error::Validation("No cells given. Use --cell 'Field name=value'.".into()));
    }
    let found = details(ctx, ws, db, &[row_id.to_string()], false).await?;
    if found.is_empty() {
        return Err(Error::Other(format!("Row {row_id} was not found in database {db}.")));
    }
    let (_, fields) = fetch_fields(ctx, ws, db).await?;
    if fields.is_empty() {
        return Err(Error::Other(format!("Database {db} has no fields.")));
    }
    let doc = collab_edit::fetch_collab_doc(&ctx.client, ws, row_id, collab_edit::COLLAB_TYPE_DATABASE_ROW).await?;
    // Encode everything first: one bad value means nothing is written.
    let mut staged = Vec::new();
    for arg in &args.cell {
        let (key, raw) = parse_cell_arg(arg)?;
        let field = collab_edit::field_for(&fields, &key)?;
        let value = cell_value(field, &raw)?;
        let current = collab_edit::current_cell_data(&doc, &field.id);
        let entries = collab_edit::encode_cell(field, &value, current.as_deref()).map_err(Error::Validation)?;
        staged.push(collab_edit::StagedCell { field: field.clone(), entries });
    }
    let since = doc.transact().state_vector();
    let updated = collab_edit::mutate_row_cells(&doc, db, &staged, row_id)?;
    let bytes = collab_edit::push_web_update(
        &ctx.client,
        ws,
        row_id,
        collab_edit::COLLAB_TYPE_DATABASE_ROW,
        &doc,
        &since,
    )
    .await?;
    if ctx.json {
        print_json(&json!({"row_id": row_id, "updated": updated, "update_bytes": bytes}));
    } else {
        println!("Updated row {row_id} ({} cell(s))", staged.len());
    }
    Ok(())
}

async fn row_rm(ctx: &Ctx, ws: &str, db: &str, row_ids: &[String]) -> Result<()> {
    let found = details(ctx, ws, db, row_ids, false).await?;
    for id in row_ids {
        if !found.iter().any(|r| str_field(r, "id", "") == id) {
            return Err(Error::Other(format!("Row {id} was not found in database {db}. Nothing was deleted.")));
        }
    }
    let doc = collab_edit::fetch_collab_doc(&ctx.client, ws, db, collab_edit::COLLAB_TYPE_DATABASE).await?;
    let since = doc.transact().state_vector();
    let mut done = Vec::new();
    for id in row_ids {
        let views = collab_edit::set_collab_row_deleted(&doc, id, true, db)?;
        done.push(json!({"row_id": id, "views": views}));
    }
    let bytes = collab_edit::push_web_update(
        &ctx.client,
        ws,
        db,
        collab_edit::COLLAB_TYPE_DATABASE,
        &doc,
        &since,
    )
    .await?;
    if ctx.json {
        print_json(&json!({"deleted": done, "update_bytes": bytes}));
    } else {
        println!("Deleted {} row(s)", row_ids.len());
    }
    Ok(())
}

fn field_type_id(text: &str) -> Result<i64> {
    let id = match text.trim().to_lowercase().as_str() {
        "text" | "richtext" | "rich_text" => 0,
        "number" => 1,
        "date" | "datetime" => 2,
        "select" | "singleselect" | "single_select" => 3,
        "multiselect" | "multi_select" | "multi" => 4,
        "checkbox" => 5,
        "url" => 6,
        "checklist" => 7,
        other => other.parse::<i64>().ok().filter(|n| (0..=7).contains(n)).ok_or_else(|| {
            Error::Validation(format!(
                "Unknown field type {text:?}. Use text, number, date, select, multiselect, checkbox, url, checklist (or 0 to 7)."
            ))
        })?,
    };
    Ok(id)
}

async fn field_add(ctx: &Ctx, ws: &str, db: &str, name: &str, field_type: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::Validation("The field name must not be empty.".into()));
    }
    let type_id = field_type_id(field_type)?;
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/database/{db}/fields"),
            Some(json!({"name": name, "field_type": type_id})),
        )
        .await?;
    if ctx.json {
        print_json(&data);
    } else {
        println!("Added field {name:?} (type {type_id}) {}", id_text(&data));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_types_by_word_and_number() {
        assert_eq!(field_type_id("Multiselect").unwrap(), 4);
        assert_eq!(field_type_id("7").unwrap(), 7);
        assert!(field_type_id("8").is_err());
        assert!(field_type_id("blob").is_err());
    }
}
