use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use appf_core::client::{path_segment, ANSWER_TOO_LARGE};
use appf_core::collab::{decode_document, holds_shared_type, Document, IN_THE_APP};
use appf_core::collab_doc::COLLAB_TYPE_DOCUMENT;
use appf_core::collab_edit::{
    decode_doc_state, fetch_collab_doc, push_web_update, COLLAB_TYPE_DATABASE_ROW,
};
use appf_core::ctx::{is_uuid, resolve_in_tree, view_names};
use appf_core::markdown::{parse_content_to_blocks, Block};
use appf_core::output::str_field;
use appf_core::render::{document_to_markdown_with_names, names_other_views};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};
use yrs::{Any, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, StateVector, Transact};

use crate::edit;
use crate::slash::{check_file, check_link, insert_in_place_of_blank_start, BlankState, BlockSpec};

pub const MULTIPART_THRESHOLD: usize = 5 * 1024 * 1024;

pub const ROW_PREFIX: &str = "row:";

const ORIGINAL_RESTORE_ID: &str = "00000000-0000-0000-0000-000000000000";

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

pub fn row_document_id(row_id: &str) -> Result<String> {
    let row = uuid::Uuid::parse_str(row_id)
        .map_err(|e| Error::Validation(format!("'{row_id}' is not a row id: {e}")))?;
    Ok(uuid::Uuid::new_v5(&row, b"document_id").to_string())
}

struct FoundDoc {
    id: String,
    name: Option<String>,
    tree: Option<Arc<Value>>,
}

impl FoundDoc {
    fn by_id(id: String) -> Self {
        Self {
            id,
            name: None,
            tree: None,
        }
    }
}

pub async fn resolve_doc(ctx: &Ctx, ws: &str, path: &str) -> Result<(String, Option<String>)> {
    find_doc(ctx, ws, path)
        .await
        .map(|found| (found.id, found.name))
}

async fn find_doc(ctx: &Ctx, ws: &str, path: &str) -> Result<FoundDoc> {
    if let Some(row) = row_id_of(path)? {
        return Ok(FoundDoc::by_id(row_document_id(row)?));
    }
    let trimmed = path.trim_matches('/');
    if is_uuid(trimmed) {
        return Ok(FoundDoc::by_id(trimmed.to_string()));
    }
    let tree = ctx.folder_tree(ws).await?;
    let node = resolve_in_tree(&tree, Some(path))?;
    let id = str_field(&node, "view_id", "");
    if id.is_empty() {
        return Err(Error::Other(format!("'{path}' has no view id.")));
    }
    if !path_segment(id).is_ok_and(|encoded| encoded == id) {
        return Err(Error::Other(format!(
            "The server sent a view id for '{path}' that cannot go into a request path; appf does not use it."
        )));
    }
    let name = Some(str_field(&node, "name", "").to_string()).filter(|n| !n.is_empty());
    Ok(FoundDoc {
        id: id.to_string(),
        name,
        tree: Some(tree),
    })
}

pub async fn resolve_doc_for_write(
    ctx: &Ctx,
    ws: &str,
    path: &str,
) -> Result<(String, Option<String>)> {
    let resolved = resolve_doc(ctx, ws, path).await?;
    if let Some(row) = row_id_of(path)? {
        ensure_row_document(ctx, ws, row, &resolved.0).await?;
    }
    Ok(resolved)
}

async fn ensure_row_document(ctx: &Ctx, ws: &str, row_id: &str, doc_id: &str) -> Result<()> {
    let exists = ctx
        .get(
            &format!("/api/workspace/{ws}/collab/{doc_id}/collab-exists"),
            &[],
        )
        .await?;
    if exists.get("exists").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    let row_path = format!("/api/workspace/v1/{ws}/collab/{row_id}/json");
    let row_type = [("collab_type", COLLAB_TYPE_DATABASE_ROW.to_string())];
    let databases_path = format!("/api/workspace/{ws}/database");
    let (row, databases) =
        tokio::join!(ctx.get(&row_path, &row_type), ctx.get(&databases_path, &[]));
    let row = row.map_err(|e| {
        Error::Other(format!(
            "Could not read row {row_id}. `appf db rows <DATABASE>` lists the row ids. ({e})"
        ))
    })?;
    let database_id = row
        .pointer("/collab/data/database_id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Other(format!("Row {row_id} does not name its database.")))?;
    let databases = databases?;
    let view_id = databases
        .as_array()
        .into_iter()
        .flatten()
        .find(|db| db.get("id").and_then(Value::as_str) == Some(database_id))
        .and_then(|db| db.pointer("/views/0/view_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            Error::Other(format!(
                "Database {database_id} has no view to create the row body from."
            ))
        })?;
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

pub async fn mark_row_body_filled(ctx: &Ctx, ws: &str, path: &str) -> Result<()> {
    let Some(row_id) = row_id_of(path)? else {
        return Ok(());
    };
    write_filled_flag(ctx, ws, row_id).await.map_err(|e| {
        Error::Other(format!(
            "The change to the body of row {row_id} was made, but the row could not be marked as having text, so the apps may show it without a body. Do not run the command again: that could make the change twice. ({e})"
        ))
    })
}

async fn write_filled_flag(ctx: &Ctx, ws: &str, row_id: &str) -> Result<()> {
    let row = uuid::Uuid::parse_str(row_id)
        .map_err(|e| Error::Validation(format!("'{row_id}' is not a row id: {e}")))?;
    let key = uuid::Uuid::new_v5(&row, b"is_document_empty").to_string();
    let doc = fetch_collab_doc(&ctx.client, ws, row_id, COLLAB_TYPE_DATABASE_ROW).await?;
    let root = doc.get_or_insert_map("data");
    let since = doc.transact().state_vector();
    {
        let txn = doc.transact();
        match root.get(&txn, "meta") {
            Some(Out::YMap(meta)) => {
                if let Some(flag) = meta.get(&txn, &key) {
                    refuse_unknown_form(&flag, &txn, "mark")?;
                }
            }
            Some(other) => {
                refuse_unknown_form(&other, &txn, "meta entry")?;
            }
            None => {}
        }
    }
    let mut txn = doc.transact_mut();
    let meta: MapRef = match root.get(&txn, "meta") {
        Some(Out::YMap(map)) => map,
        _ => root.insert(
            &mut txn,
            "meta",
            MapPrelim::from_iter(Vec::<(&str, In)>::new()),
        ),
    };
    if matches!(meta.get(&txn, &key), Some(Out::Any(Any::Bool(false)))) {
        return Ok(());
    }
    meta.insert(&mut txn, key, false);
    drop(txn);
    push_web_update(
        &ctx.client,
        ws,
        row_id,
        COLLAB_TYPE_DATABASE_ROW,
        &doc,
        &since,
    )
    .await?;
    Ok(())
}

fn refuse_unknown_form(found: &Out, txn: &impl ReadTxn, what: &str) -> Result<()> {
    if holds_shared_type(found, txn) {
        return Err(Error::Validation(format!(
            "the {what} of the row is stored in a form that appf does not overwrite"
        )));
    }
    Ok(())
}

pub async fn fetch_document(ctx: &Ctx, ws: &str, id: &str) -> Result<Document> {
    let data = ctx
        .get(
            &format!("/api/workspace/v1/{ws}/collab/{id}"),
            &[("collab_type", COLLAB_TYPE_DOCUMENT.to_string())],
        )
        .await
        .map_err(|e| read_as_json_instead(id, not_a_doc(id, e)))?;
    let bytes = decode_doc_state(&data)?;
    drop(data);
    decode_document(&bytes).map_err(|e| read_as_json_instead(id, e))
}

fn read_as_json_instead(id: &str, e: Error) -> Error {
    let message = e.to_string();
    if !(message.contains(IN_THE_APP) || message.starts_with(ANSWER_TOO_LARGE)) {
        return e;
    }
    let advice =
        format!("To read it, try `appf doc get {id} --format json`, which the server decodes.");
    match e {
        Error::Validation(refusal) => Error::Validation(format!("{refusal} {advice}")),
        _ => Error::Other(format!("{message} {advice}")),
    }
}

pub(crate) fn split_if_too_large(e: Error) -> Error {
    let message = e.to_string();
    if message.starts_with(ANSWER_TOO_LARGE) {
        Error::Other(format!(
            "{message} Split the page into smaller pages {IN_THE_APP}."
        ))
    } else {
        e
    }
}

fn not_a_doc(id: &str, e: Error) -> Error {
    match e.status() {
        Some(404) => Error::Other(format!(
            "No document with id {id}. Check the path with `appf ls`, or that it is a page and not a database. ({e})"
        )),
        _ => split_if_too_large(e),
    }
}

pub(crate) struct OpenDoc {
    pub(crate) ws: String,
    pub(crate) id: String,
    pub(crate) doc: Doc,
    before: StateVector,
}

impl OpenDoc {
    pub(crate) async fn existing(ctx: &Ctx, path: &str) -> Result<Self> {
        let ws = ctx.workspace_id().await?;
        let (id, _) = resolve_doc(ctx, &ws, path).await?;
        Self::fetch(ctx, ws, id).await
    }

    pub(crate) async fn for_new_blocks(ctx: &Ctx, path: &str) -> Result<Self> {
        let ws = ctx.workspace_id().await?;
        let (id, _) = resolve_doc_for_write(ctx, &ws, path).await?;
        Self::fetch(ctx, ws, id).await
    }

    async fn fetch(ctx: &Ctx, ws: String, id: String) -> Result<Self> {
        let doc = fetch_collab_doc(&ctx.client, &ws, &id, COLLAB_TYPE_DOCUMENT)
            .await
            .map_err(|e| not_a_doc(&id, e))?;
        let before = doc.transact().state_vector();
        Ok(Self {
            ws,
            id,
            doc,
            before,
        })
    }

    pub(crate) async fn push(&self, ctx: &Ctx) -> Result<usize> {
        let (ws, id) = (&self.ws, &self.id);
        push_web_update(
            &ctx.client,
            ws,
            id,
            COLLAB_TYPE_DOCUMENT,
            &self.doc,
            &self.before,
        )
        .await
    }
}

const NAME_LOOKUP_LIMIT: Duration = Duration::from_secs(5);

pub async fn get_markdown(ctx: &Ctx, path: &str) -> Result<Value> {
    get_markdown_with_limit(ctx, path, NAME_LOOKUP_LIMIT).await
}

pub async fn get_markdown_with_limit(
    ctx: &Ctx,
    path: &str,
    name_lookup: Duration,
) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let FoundDoc { id, name, tree } = find_doc(ctx, &ws, path).await?;
    let document = fetch_document(ctx, &ws, &id).await?;
    let names = match tree {
        _ if !names_other_views(&document) => HashMap::new(),
        Some(tree) => view_names(&tree),
        None => match tokio::time::timeout(name_lookup, ctx.folder_tree(&ws)).await {
            Ok(Ok(tree)) => view_names(&tree),
            Ok(Err(_)) | Err(_) => HashMap::new(),
        },
    };
    let markdown = document_to_markdown_with_names(&document, name.as_deref(), &names);
    Ok(json!({"view_id": id, "name": name, "markdown": markdown}))
}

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

pub(crate) async fn block_listing(
    ctx: &Ctx,
    path: &str,
    rows: fn(&Document) -> Vec<Value>,
) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let (id, _) = resolve_doc(ctx, &ws, path).await?;
    let document = fetch_document(ctx, &ws, &id).await?;
    Ok(json!({
        "view_id": id,
        "page_id": document.page_id,
        "blocks": rows(&document),
        "dangling_ids": edit::dangling_ids(&document),
    }))
}

pub async fn blocks(ctx: &Ctx, path: &str) -> Result<Value> {
    block_listing(ctx, path, |document| {
        edit::top_level_blocks(document)
            .into_iter()
            .map(|r| json!({"index": r.index, "id": r.id, "type": r.ty, "preview": r.preview}))
            .collect()
    })
    .await
}

struct Stopped {
    written: usize,
    total: usize,
    cause: Error,
}

impl Stopped {
    fn into_error(self) -> Error {
        let Stopped {
            written,
            total,
            cause,
        } = self;
        let stopped = format!("Append stopped after {written} of {total} block(s): {cause}");
        if written == 0 {
            return Error::Other(stopped);
        }
        Error::Other(format!(
            "{stopped}. What was sent before that is in the document, and the same command would add it a second time. See what is there with `appf doc get <PATH>`, then append only the rest."
        ))
    }
}

async fn append_blocks(
    ctx: &Ctx,
    ws: &str,
    page_id: &str,
    blocks: Vec<Value>,
) -> std::result::Result<usize, Stopped> {
    let total = blocks.len();
    for (written, block) in blocks.into_iter().enumerate() {
        ctx.send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{page_id}/append-block"),
            Some(json!({ "blocks": [block] })),
        )
        .await
        .map_err(|cause| Stopped {
            written,
            total,
            cause,
        })?;
    }
    Ok(total)
}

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

pub async fn append(ctx: &Ctx, path: &str, content: &str) -> Result<Value> {
    let blocks = parse_markdown(content)?;
    let ws = ctx.workspace_id().await?;
    let (id, _) = resolve_doc_for_write(ctx, &ws, path).await?;
    let blocks = blocks
        .into_iter()
        .map(|block| serde_json::to_value(block).map(server_order))
        .collect::<std::result::Result<Vec<Value>, _>>()?;
    let first_read = lone_blank_paragraph(ctx, &ws, &id).await;
    let count = match append_blocks(ctx, &ws, &id, blocks).await {
        Ok(count) => count,
        Err(stopped) => {
            if stopped.written > 0 {
                finish_a_part(ctx, &ws, path, &id, first_read).await;
            }
            return Err(stopped.into_error());
        }
    };
    mark_row_body_filled(ctx, &ws, path).await?;
    let mut out = json!({"view_id": id, "block_count": count});
    if count == 0 {
        return Ok(out);
    }
    let (key, value) = match first_read {
        Ok(None) => return Ok(out),
        Ok(Some(blank)) => match remove_blank_above_content(ctx, &ws, &id, &blank).await {
            Ok(true) => ("replaced_empty_paragraph", blank),
            Ok(false) => return Ok(out),
            Err(e) => ("note", format!(
                "The text was added, but the empty first paragraph (block {blank}) may still be above it. `appf doc rm-block` removes it. ({e})"
            )),
        },
        Err(e) => ("note", format!(
            "The text was added, but the document could not be read first. If it held only an empty paragraph, that one is still above the text. ({e})"
        )),
    };
    if let Some(map) = out.as_object_mut() {
        map.insert(key.into(), json!(value));
    }
    Ok(out)
}

async fn finish_a_part(
    ctx: &Ctx,
    ws: &str,
    path: &str,
    id: &str,
    first_read: Result<Option<String>>,
) {
    let _ = mark_row_body_filled(ctx, ws, path).await;
    if let Ok(Some(blank)) = first_read {
        let _ = remove_blank_above_content(ctx, ws, id, &blank).await;
    }
}

async fn lone_blank_paragraph(ctx: &Ctx, ws: &str, id: &str) -> Result<Option<String>> {
    let doc = fetch_collab_doc(&ctx.client, ws, id, COLLAB_TYPE_DOCUMENT).await?;
    crate::slash::blank_start(&doc)
}

async fn remove_blank_above_content(ctx: &Ctx, ws: &str, id: &str, blank: &str) -> Result<bool> {
    let doc = fetch_collab_doc(&ctx.client, ws, id, COLLAB_TYPE_DOCUMENT).await?;
    match crate::slash::blank_state(&doc, blank)? {
        BlankState::NoLongerBlankOnTop => return Ok(false),
        BlankState::Alone => {
            return Err(Error::Other(
                "The server does not show the added blocks in the document yet.".into(),
            ))
        }
        BlankState::AboveOtherBlocks => {}
    }
    let before = doc.transact().state_vector();
    edit::remove_blocks(&doc, &[blank.to_string()])?;
    push_web_update(&ctx.client, ws, id, COLLAB_TYPE_DOCUMENT, &doc, &before).await?;
    Ok(true)
}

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

pub enum Source<'a> {
    Url(&'a str),
    File(&'a Path),
}

pub async fn upload(ctx: &Ctx, ws: &str, doc_id: &str, file: &Path) -> Result<(String, usize)> {
    let (url, content) = upload_content(ctx, ws, doc_id, file).await?;
    Ok((url, content.len()))
}

async fn upload_content(
    ctx: &Ctx,
    ws: &str,
    doc_id: &str,
    file: &Path,
) -> Result<(String, Vec<u8>)> {
    let content = appf_core::local_file::read_regular_file(file)
        .map_err(|e| Error::Other(format!("Cannot read {}: {e}", file.display())))?;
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
    let leaves_its_segment =
        |ch: char| matches!(ch, '/' | '\\' | '?' | '#' | '%') || ch.is_control();
    if matches!(file_id.as_str(), "." | "..") || file_id.chars().any(leaves_its_segment) {
        return Err(Error::Other(
            "The upload answer has a file_id that cannot go into a URL; appf does not use it."
                .into(),
        ));
    }
    let base = ctx.client.base_url().await;
    let base = base.trim_end_matches('/');
    let url = format!("{base}/api/file_storage/{ws}/v1/blob/{doc_id}/{file_id}");
    Ok((url, content))
}

pub(crate) fn file_name(source: &Source<'_>) -> String {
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

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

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

pub fn image_data(url: &str, uploaded: bool) -> Value {
    json!({"url": url, "caption": "", "align": "center", "image_type": if uploaded { 1 } else { 2 }})
}

fn be16(bytes: &[u8], at: usize) -> Option<u32> {
    let pair: [u8; 2] = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
    Some(u32::from(u16::from_be_bytes(pair)))
}

fn le16(bytes: &[u8], at: usize) -> Option<u32> {
    let pair: [u8; 2] = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
    Some(u32::from(u16::from_le_bytes(pair)))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let four: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(four))
}

fn le24(bytes: &[u8], at: usize) -> Option<u32> {
    let three = bytes.get(at..at.checked_add(3)?)?;
    Some(
        three
            .iter()
            .rev()
            .fold(0, |sum, byte| (sum << 8) | u32::from(*byte)),
    )
}

fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            at += 2;
            continue;
        }
        let frame = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if frame {
            return Some((be16(bytes, at + 7)?, be16(bytes, at + 5)?));
        }
        if matches!(marker, 0xD9 | 0xDA) {
            return None;
        }
        at = at
            .checked_add(2)?
            .checked_add(be16(bytes, at + 2)? as usize)?;
    }
}

fn webp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    match bytes.get(12..16)? {
        b"VP8X" => Some((le24(bytes, 24)? + 1, le24(bytes, 27)? + 1)),
        b"VP8 " => Some((le16(bytes, 26)? & 0x3FFF, le16(bytes, 28)? & 0x3FFF)),
        b"VP8L" => {
            let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
            Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
        }
        _ => None,
    }
}

pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let size = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        (be32(bytes, 16)?, be32(bytes, 20)?)
    } else if bytes.starts_with(b"GIF8") {
        (le16(bytes, 6)?, le16(bytes, 8)?)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        jpeg_size(bytes)?
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice()) {
        webp_size(bytes)?
    } else {
        return None;
    };
    (size.0 > 0 && size.1 > 0).then_some(size)
}

pub fn uploaded_image_data(url: &str, content: &[u8]) -> Value {
    let mut data = image_data(url, true);
    if let (Some((width, _)), Some(map)) = (image_size(content), data.as_object_mut()) {
        map.insert("width".into(), json!(width));
    }
    data
}

pub async fn insert_media(
    ctx: &Ctx,
    path: &str,
    ty: &str,
    source: Source<'_>,
    name: Option<&str>,
    index: Option<u32>,
) -> Result<Value> {
    match source {
        Source::Url(url) => check_link(url)?,
        Source::File(file) => check_file(file)?,
    }
    let open = OpenDoc::for_new_blocks(ctx, path).await?;
    let name = name
        .map(str::to_string)
        .unwrap_or_else(|| file_name(&source));
    let data = match source {
        Source::Url(url) if ty == "video" => video_data(url, &name, None),
        Source::Url(url) => image_data(url, false),
        Source::File(file) => {
            let (url, content) = upload_content(ctx, &open.ws, &open.id, file).await?;
            if ty == "video" {
                video_data(&url, &name, Some(content.len()))
            } else {
                uploaded_image_data(&url, &content)
            }
        }
    };
    let spec = BlockSpec::bare(ty, data);
    let (block_id, at, blank) = insert_in_place_of_blank_start(&open.doc, &spec, index)?;
    let bytes = open.push(ctx).await?;
    mark_row_body_filled(ctx, &open.ws, path).await?;
    let mut out = json!({
        "view_id": open.id, "block_id": block_id, "type": ty, "index": at,
        "data": spec.data, "update_bytes": bytes,
    });
    if let (Some(blank), Some(map)) = (blank, out.as_object_mut()) {
        map.insert("replaced_empty_paragraph".into(), json!(blank));
    }
    Ok(out)
}

pub async fn remove(ctx: &Ctx, path: &str, ids: &[String]) -> Result<Value> {
    let open = OpenDoc::existing(ctx, path).await?;
    let removed = edit::remove_blocks(&open.doc, ids)?;
    let bytes = open.push(ctx).await?;
    Ok(json!({"view_id": open.id, "removed": removed, "update_bytes": bytes}))
}
