//! The commands: each returns a JSON value; `lib.rs` prints it.

use std::path::Path;

use appf_core::collab::{decode_document, Document};
use appf_core::collab_doc::COLLAB_TYPE_DOCUMENT;
use appf_core::collab_edit::{
    decode_doc_state, fetch_collab_doc, push_web_update, COLLAB_TYPE_DATABASE_ROW,
};
use appf_core::ctx::is_uuid;
use appf_core::markdown::{parse_content_to_blocks, Block};
use appf_core::output::str_field;
use appf_core::render::document_to_markdown;
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};
use yrs::{Any, In, Map, MapPrelim, MapRef, Out, ReadTxn, Transact};

use crate::edit;

/// Files at or above this size go up in parts (the server's single-PUT limit).
pub const MULTIPART_THRESHOLD: usize = 5 * 1024 * 1024;

/// The prefix that names a database row's body: `row:<ROW_ID>`.
pub const ROW_PREFIX: &str = "row:";

/// All-zero id: a database that was never restored from a backup.
const ORIGINAL_RESTORE_ID: &str = "00000000-0000-0000-0000-000000000000";

/// The row id when PATH has the form `row:<ROW_ID>`.
pub fn row_id_of(path: &str) -> Result<Option<&str>> {
    let Some(row) = path.trim().strip_prefix(ROW_PREFIX) else {
        return Ok(None);
    };
    if is_uuid(row) {
        Ok(Some(row))
    } else {
        Err(Error::Validation(format!(
            "'{path}' is not a row. Write row:<ROW_ID>; `appf db rows <DATABASE>` lists the ids."
        )))
    }
}

/// The id of the document that holds a database row's body. The apps derive
/// it from the row id the same way.
pub fn row_document_id(row_id: &str) -> Result<String> {
    let row = uuid::Uuid::parse_str(row_id)
        .map_err(|e| Error::Validation(format!("'{row_id}' is not a row id: {e}")))?;
    Ok(uuid::Uuid::new_v5(&row, b"document_id").to_string())
}

/// The document id for PATH, and the page name when PATH went through the
/// folder tree. A bare id is used as given. `row:<ROW_ID>` names the body of
/// a database row (row documents are not in the tree).
pub async fn resolve_doc(ctx: &Ctx, ws: &str, path: &str) -> Result<(String, Option<String>)> {
    if let Some(row) = row_id_of(path)? {
        return Ok((row_document_id(row)?, None));
    }
    let trimmed = path.trim_matches('/');
    if is_uuid(trimmed) {
        return Ok((trimmed.to_string(), None));
    }
    let node = ctx.resolve_path(ws, Some(path)).await?;
    let id = str_field(&node, "view_id", "");
    if id.is_empty() {
        return Err(Error::Other(format!("'{path}' has no view id.")));
    }
    let name = Some(str_field(&node, "name", "").to_string()).filter(|n| !n.is_empty());
    Ok((id.to_string(), name))
}

/// Like `resolve_doc`, for commands that write: a row that has no body yet
/// gets an empty one first.
pub async fn resolve_doc_for_write(ctx: &Ctx, ws: &str, path: &str) -> Result<(String, Option<String>)> {
    let resolved = resolve_doc(ctx, ws, path).await?;
    if let Some(row) = row_id_of(path)? {
        ensure_row_document(ctx, ws, row, &resolved.0).await?;
    }
    Ok(resolved)
}

/// Create the empty body of a row when the server has none. The request is
/// the one the web app sends when a person first opens a row.
async fn ensure_row_document(ctx: &Ctx, ws: &str, row_id: &str, doc_id: &str) -> Result<()> {
    let exists = ctx
        .get(&format!("/api/workspace/{ws}/collab/{doc_id}/collab-exists"), &[])
        .await?;
    if exists.get("exists").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    let row = ctx
        .get(
            &format!("/api/workspace/v1/{ws}/collab/{row_id}/json"),
            &[("collab_type", COLLAB_TYPE_DATABASE_ROW.to_string())],
        )
        .await
        .map_err(|e| {
            Error::Other(format!(
                "Could not read row {row_id}. `appf db rows <DATABASE>` lists the row ids. ({e})"
            ))
        })?;
    let database_id = row
        .pointer("/collab/data/database_id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Other(format!("Row {row_id} does not name its database.")))?;
    let databases = ctx.get(&format!("/api/workspace/{ws}/database"), &[]).await?;
    let view_id = databases
        .as_array()
        .into_iter()
        .flatten()
        .find(|db| db.get("id").and_then(Value::as_str) == Some(database_id))
        .and_then(|db| db.pointer("/views/0/view_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Other(format!("Database {database_id} has no view to create the row body from.")))?;
    let body = json!({
        "request_id": uuid::Uuid::new_v4().to_string(),
        "database_id": database_id,
        "database_restore_id": ORIGINAL_RESTORE_ID,
        "row_id": row_id,
        "source_view_id": view_id,
        "name": "",
        "contribution": {"kind": "default_schema", "schema_version": "v1"},
    });
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{ws}/v2/page-view/row-document"),
        Some(body),
    )
    .await
    .map_err(|e| {
        Error::Other(format!(
            "The server did not create the body of row {row_id}. Open the row once in the app, then run this again. ({e})"
        ))
    })?;
    Ok(())
}

/// After a write to a row's body: tell the database that the row has
/// content, so the grid shows the page mark beside the row. Does nothing for
/// a page.
pub async fn mark_row_body_filled(ctx: &Ctx, ws: &str, path: &str) -> Result<()> {
    let Some(row_id) = row_id_of(path)? else {
        return Ok(());
    };
    let row = uuid::Uuid::parse_str(row_id)
        .map_err(|e| Error::Validation(format!("'{row_id}' is not a row id: {e}")))?;
    let key = uuid::Uuid::new_v5(&row, b"is_document_empty").to_string();
    let doc = fetch_collab_doc(&ctx.client, ws, row_id, COLLAB_TYPE_DATABASE_ROW).await?;
    // A row collab is `data: { data: {cells, ...}, meta: {...} }`.
    let root = doc.get_or_insert_map("data");
    let since = doc.transact().state_vector();
    let mut txn = doc.transact_mut();
    let meta: MapRef = match root.get(&txn, "meta") {
        Some(Out::YMap(map)) => map,
        _ => root.insert(&mut txn, "meta", MapPrelim::from_iter(Vec::<(&str, In)>::new())),
    };
    if matches!(meta.get(&txn, &key), Some(Out::Any(Any::Bool(false)))) {
        return Ok(());
    }
    meta.insert(&mut txn, key, false);
    drop(txn);
    push_web_update(&ctx.client, ws, row_id, COLLAB_TYPE_DATABASE_ROW, &doc, &since).await?;
    Ok(())
}

/// Read the document collab and decode it.
pub async fn fetch_document(ctx: &Ctx, ws: &str, id: &str) -> Result<Document> {
    let data = ctx
        .get(
            &format!("/api/workspace/v1/{ws}/collab/{id}"),
            &[("collab_type", COLLAB_TYPE_DOCUMENT.to_string())],
        )
        .await
        .map_err(|e| not_a_doc(id, e))?;
    let bytes = decode_doc_state(&data)?;
    decode_document(&bytes)
}

fn not_a_doc(id: &str, e: Error) -> Error {
    match e.status() {
        Some(404) => Error::Other(format!(
            "No document with id {id}. Check the path with `appf ls`, or that it is a page and not a database. ({e})"
        )),
        _ => e,
    }
}

/// `doc get --format markdown`: the document as Markdown.
pub async fn get_markdown(ctx: &Ctx, path: &str) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let (id, name) = resolve_doc(ctx, &ws, path).await?;
    let document = fetch_document(ctx, &ws, &id).await?;
    let markdown = document_to_markdown(&document, name.as_deref());
    Ok(json!({"view_id": id, "name": name, "markdown": markdown}))
}

/// `doc get --format json`: the server's JSON form of the document.
pub async fn get_json(ctx: &Ctx, path: &str) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let (id, _) = resolve_doc(ctx, &ws, path).await?;
    ctx.get(
        &format!("/api/workspace/v1/{ws}/collab/{id}/json"),
        &[("collab_type", COLLAB_TYPE_DOCUMENT.to_string())],
    )
    .await
    .map_err(|e| not_a_doc(&id, e))
}

/// `doc blocks`: the top-level blocks.
pub async fn blocks(ctx: &Ctx, path: &str) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let (id, _) = resolve_doc(ctx, &ws, path).await?;
    let document = fetch_document(ctx, &ws, &id).await?;
    let rows: Vec<Value> = edit::top_level_blocks(&document)
        .into_iter()
        .map(|r| json!({"index": r.index, "id": r.id, "type": r.ty, "preview": r.preview}))
        .collect();
    Ok(json!({
        "view_id": id,
        "page_id": document.page_id,
        "blocks": rows,
        "dangling_ids": edit::dangling_ids(&document),
    }))
}

/// Port of `append_blocks_ordered`: one `append-block` call per top-level
/// block, in order (the endpoint puts the blocks of one call in reverse).
/// The source pre-reverses every child list; on server 0.22.6 (checked
/// live) list children keep their order and only table rows and cells come
/// out reversed, so only tables are pre-reversed here.
pub async fn append_blocks(ctx: &Ctx, ws: &str, page_id: &str, blocks: Vec<Block>) -> Result<usize> {
    let total = blocks.len();
    for (index, block) in blocks.into_iter().enumerate() {
        let block = server_order(serde_json::to_value(block)?);
        ctx.send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{page_id}/append-block"),
            Some(json!({ "blocks": [block] })),
        )
        .await
        .map_err(|e| {
            Error::Other(format!(
                "Append stopped after {index} of {total} block(s): {e}"
            ))
        })?;
    }
    Ok(total)
}

/// Reverse the child lists inside a table (rows, and cells in each row).
pub fn server_order(mut block: Value) -> Value {
    fn reverse_all(mut block: Value) -> Value {
        if let Some(children) = block.get_mut("children").and_then(Value::as_array_mut) {
            *children = children.drain(..).rev().map(reverse_all).collect();
        }
        block
    }
    let is_table = block
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.starts_with("simple_table") || t == "table");
    if is_table {
        return reverse_all(block);
    }
    if let Some(children) = block.get_mut("children").and_then(Value::as_array_mut) {
        *children = children.drain(..).map(server_order).collect();
    }
    block
}

fn parse_markdown(content: &str) -> Result<Vec<Block>> {
    if content.trim().is_empty() {
        return Err(Error::Validation(
            "The content is empty. Give --content, --file, or text on standard input.".into(),
        ));
    }
    parse_content_to_blocks(content, "markdown").map_err(Error::Other)
}

/// `doc append`: Markdown added at the end of the document.
pub async fn append(ctx: &Ctx, path: &str, content: &str) -> Result<Value> {
    let blocks = parse_markdown(content)?;
    let ws = ctx.workspace_id().await?;
    let (id, _) = resolve_doc_for_write(ctx, &ws, path).await?;
    let count = append_blocks(ctx, &ws, &id, blocks).await?;
    mark_row_body_filled(ctx, &ws, path).await?;
    Ok(json!({"view_id": id, "block_count": count}))
}

/// `save`: a new page under PARENT_PATH with Markdown content. Port of
/// `cmd_save` + `create_page_with_blocks`.
pub async fn save(ctx: &Ctx, parent: &str, title: &str, content: &str) -> Result<Value> {
    if parent.trim_matches('/').is_empty() {
        return Err(Error::Validation(
            "Save needs a space or page as PARENT_PATH; a page made at the workspace root would become a space.".into(),
        ));
    }
    if title.trim().is_empty() {
        return Err(Error::Validation("The title is empty.".into()));
    }
    let blocks = parse_markdown(content)?;
    let ws = ctx.workspace_id().await?;
    let parent_id = ctx.resolve_view_id(&ws, parent).await?;
    if parent_id == ws {
        return Err(Error::Validation(
            "PARENT_PATH is the workspace itself; give a space or page.".into(),
        ));
    }
    let count = blocks.len();
    let page = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view"),
            Some(json!({
                "parent_view_id": parent_id,
                "layout": 0,
                "name": title,
                "page_data": {"type": "page", "children": blocks},
            })),
        )
        .await?;
    Ok(json!({"page": page, "block_count": count}))
}

/// Where a media block's file comes from.
pub enum Source<'a> {
    Url(&'a str),
    File(&'a Path),
}

/// Upload a local file into the document's folder of file storage and
/// return (url, size). The URL carries the file id exactly as the server
/// gave it (the core's `file_blob_url_v1` percent-encodes it).
pub async fn upload(ctx: &Ctx, ws: &str, doc_id: &str, file: &Path) -> Result<(String, usize)> {
    let content = std::fs::read(file).map_err(|e| {
        Error::Other(format!("Cannot read {}: {e}", file.display()))
    })?;
    let content_type = mime_guess::from_path(file)
        .first_raw()
        .unwrap_or("application/octet-stream");
    let answer = if content.len() >= MULTIPART_THRESHOLD {
        ctx.client
            .upload_file_multipart(ws, doc_id, &content, content_type)
            .await?
    } else {
        ctx.client
            .upload_file_blob_v1(ws, doc_id, &content, content_type)
            .await?
    };
    let file_id = match answer.get("file_id") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        _ => return Err(Error::Other("The upload answer has no file_id.".into())),
    };
    let base = ctx.client.base_url().await;
    let base = base.trim_end_matches('/');
    Ok((
        format!("{base}/api/file_storage/{ws}/v1/blob/{doc_id}/{file_id}"),
        content.len(),
    ))
}

fn file_name(source: &Source<'_>) -> String {
    match source {
        Source::File(p) => p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Source::Url(u) => u
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_string(),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The block data the web editor writes for a video.
pub fn video_data(url: &str, name: &str, uploaded_size: Option<usize>) -> Value {
    match uploaded_size {
        None => json!({
            "url": url, "name": name, "uploaded_at": now_ms(),
            "url_type": "network", "video_type": 2,
        }),
        Some(size) => json!({
            "url": url, "name": name, "file_size": size, "uploaded_at": now_ms(),
            "url_type": "cloud", "video_type": 1,
            "retry_local_url": "", "pending_upload_id": "",
            "upload_error": false, "upload_error_code": null,
        }),
    }
}

/// The block data for an image: `url` and `caption` as the importer writes
/// them, plus `image_type` (1 = stored in AppFlowy, 2 = outside link).
pub fn image_data(url: &str, uploaded: bool) -> Value {
    json!({"url": url, "caption": "", "image_type": if uploaded { 1 } else { 2 }})
}

/// `doc video` / `doc image`: upload if needed, then add the block through
/// a Yjs web-update.
pub async fn insert_media(
    ctx: &Ctx,
    path: &str,
    ty: &str,
    source: Source<'_>,
    name: Option<&str>,
    index: Option<u32>,
) -> Result<Value> {
    if let Source::Url(u) = source {
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            return Err(Error::Validation(format!(
                "'{u}' is not an http(s) link. Use --file for a local file."
            )));
        }
    }
    if let Source::File(f) = source {
        if !f.is_file() {
            return Err(Error::Validation(format!("No file at {}.", f.display())));
        }
    }
    let ws = ctx.workspace_id().await?;
    let (id, _) = resolve_doc_for_write(ctx, &ws, path).await?;
    // Read first, so a wrong id fails before anything is uploaded.
    let doc = fetch_collab_doc(&ctx.client, &ws, &id, COLLAB_TYPE_DOCUMENT)
        .await
        .map_err(|e| not_a_doc(&id, e))?;
    let (url, size) = match source {
        Source::Url(u) => (u.to_string(), None),
        Source::File(f) => {
            let (url, size) = upload(ctx, &ws, &id, f).await?;
            (url, Some(size))
        }
    };
    let name = name.map(str::to_string).unwrap_or_else(|| file_name(&source));
    let data = match ty {
        "video" => video_data(&url, &name, size),
        _ => image_data(&url, size.is_some()),
    };
    let before = doc.transact().state_vector();
    let (block_id, at) = edit::insert_media_block(&doc, ty, &data, index)?;
    let bytes = push_web_update(&ctx.client, &ws, &id, COLLAB_TYPE_DOCUMENT, &doc, &before).await?;
    mark_row_body_filled(ctx, &ws, path).await?;
    Ok(json!({
        "view_id": id, "block_id": block_id, "type": ty, "index": at,
        "data": data, "update_bytes": bytes,
    }))
}

/// `doc rm-block`: remove blocks through a Yjs web-update.
pub async fn remove(ctx: &Ctx, path: &str, ids: &[String]) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let (id, _) = resolve_doc(ctx, &ws, path).await?;
    let doc = fetch_collab_doc(&ctx.client, &ws, &id, COLLAB_TYPE_DOCUMENT)
        .await
        .map_err(|e| not_a_doc(&id, e))?;
    let before = doc.transact().state_vector();
    let removed = edit::remove_blocks(&doc, ids)?;
    let bytes = push_web_update(&ctx.client, &ws, &id, COLLAB_TYPE_DOCUMENT, &doc, &before).await?;
    Ok(json!({"view_id": id, "removed": removed, "update_bytes": bytes}))
}
