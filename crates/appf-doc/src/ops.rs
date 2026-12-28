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
use appf_core::ctx::{
    is_uuid, is_workspace_root, names_the_workspace, refuse_an_empty_path, resolve_in_tree,
    view_names,
};
use appf_core::markdown::{is_blank_text, parse_content_to_blocks, Block};
use appf_core::mention_lookup::Mentions;
use appf_core::output::str_field;
use appf_core::page_lock::PageLock;
use appf_core::render::{document_to_markdown_with_names, names_other_views};
use appf_core::symbols::blocks_with_typed_symbols;
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};
use yrs::{Any, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, StateVector, Transact};

use crate::actions::with_runs;
use crate::blank::{
    blank_lines_of_a_page_with_nothing_else, blank_state, first_paragraph_id, BlankState,
};
use crate::edit;
use crate::slash::{
    check_file, check_link, insert_in_place_of_blank_start, insert_tree, spec_of, BlockSpec,
};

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
    row: Option<String>,
}

impl FoundDoc {
    fn by_id(id: String) -> Self {
        Self {
            id,
            name: None,
            tree: None,
            row: None,
        }
    }

    fn of_row(row: &str) -> Result<Self> {
        Ok(Self {
            row: Some(row.to_string()),
            ..Self::by_id(row_document_id(row)?)
        })
    }
}

pub async fn resolve_doc(ctx: &Ctx, ws: &str, path: &str) -> Result<(String, Option<String>)> {
    find_doc(ctx, ws, path)
        .await
        .map(|found| (found.id, found.name))
}

async fn find_doc(ctx: &Ctx, ws: &str, path: &str) -> Result<FoundDoc> {
    if let Some(row) = row_id_of(path)? {
        return FoundDoc::of_row(row);
    }
    refuse_an_empty_path(path)?;
    if is_workspace_root(path) {
        return Err(names_the_workspace(path));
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
        row: None,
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
    let databases_path = format!("/api/workspace/{ws}/database");
    let (row, databases) = tokio::join!(read_row(ctx, ws, row_id), ctx.get(&databases_path, &[]));
    let row = row?;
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

async fn read_row(ctx: &Ctx, ws: &str, row_id: &str) -> Result<Value> {
    ctx.get(
        &format!("/api/workspace/v1/{ws}/collab/{row_id}/json"),
        &[("collab_type", COLLAB_TYPE_DATABASE_ROW.to_string())],
    )
    .await
    .map_err(|e| {
        let read = if e.is_not_found() {
            format!("No row {row_id} in this workspace.")
        } else {
            format!("Could not read row {row_id}.")
        };
        Error::Other(format!(
            "{read} `appf db rows <DATABASE>` lists the row ids. ({e})"
        ))
    })
}

async fn a_row_without_a_body(ctx: &Ctx, ws: &str, found: &FoundDoc, e: Error) -> Result<()> {
    match &found.row {
        Some(row) if e.is_not_found() => read_row(ctx, ws, row).await.map(|_| ()),
        _ => Err(e),
    }
}

async fn fetch_found_document(ctx: &Ctx, ws: &str, found: &FoundDoc) -> Result<Option<Document>> {
    let id = &found.id;
    match fetch_document_state(ctx, ws, id).await {
        Ok(data) => decode_fetched_document(id, data).map(Some),
        Err(e) => a_row_without_a_body(ctx, ws, found, e)
            .await
            .map(|()| None)
            .map_err(|e| read_as_json_instead(id, not_a_doc(id, e))),
    }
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
    let data = fetch_document_state(ctx, ws, id)
        .await
        .map_err(|e| read_as_json_instead(id, not_a_doc(id, e)))?;
    decode_fetched_document(id, data)
}

async fn fetch_document_state(ctx: &Ctx, ws: &str, id: &str) -> Result<Value> {
    ctx.get(
        &format!("/api/workspace/v1/{ws}/collab/{id}"),
        &[("collab_type", COLLAB_TYPE_DOCUMENT.to_string())],
    )
    .await
}

fn decode_fetched_document(id: &str, data: Value) -> Result<Document> {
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

async fn refuse_a_read_only_page(ctx: &Ctx, ws: &str, view_id: &str) -> Result<()> {
    let page = ctx.open_view(ws, view_id).await?;
    if !page.can_write {
        return Err(Error::Validation(format!(
            "Page {view_id} is shared with you to read, not to edit, so its text cannot be changed. \
             Ask the person who shared it for \"can edit\"."
        )));
    }
    if page.view.get("is_locked").and_then(Value::as_bool) == Some(true) {
        return Err(Error::Validation(format!(
            "Page {view_id} is locked, so its text cannot be changed, as in the web app. \
             Unlock it with `appf page unlock {view_id}`, then run the command again."
        )));
    }
    Ok(())
}

pub(crate) struct OpenDoc {
    pub(crate) ws: String,
    pub(crate) id: String,
    pub(crate) doc: Doc,
    before: StateVector,
    lock: Option<Arc<PageLock>>,
}

impl OpenDoc {
    pub(crate) async fn existing(ctx: &Ctx, path: &str) -> Result<Self> {
        let ws = ctx.workspace_id().await?;
        let (id, _) = resolve_doc(ctx, &ws, path).await?;
        Self::fetch(ctx, ws, id).await
    }

    pub(crate) async fn to_change(ctx: &Ctx, path: &str) -> Result<Self> {
        let (ws, id) = Self::changeable(ctx, path).await?;
        Self::fetch_locked(ctx, ws, id).await
    }

    pub(crate) async fn to_mark(ctx: &Ctx, path: &str) -> Result<Self> {
        let ws = ctx.workspace_id().await?;
        let (id, _) = resolve_doc(ctx, &ws, path).await?;
        Self::fetch_locked(ctx, ws, id).await
    }

    async fn fetch_locked(ctx: &Ctx, ws: String, id: String) -> Result<Self> {
        let lock = ctx.lock_page(&id).await?;
        let mut open = Self::fetch(ctx, ws, id).await?;
        open.lock = lock.map(Arc::new);
        Ok(open)
    }

    async fn changeable(ctx: &Ctx, path: &str) -> Result<(String, String)> {
        let ws = ctx.workspace_id().await?;
        let (id, _) = resolve_doc(ctx, &ws, path).await?;
        if row_id_of(path)?.is_none() {
            refuse_a_read_only_page(ctx, &ws, &id).await?;
        }
        Ok((ws, id))
    }

    pub(crate) async fn for_new_blocks(ctx: &Ctx, path: &str) -> Result<Self> {
        let ws = ctx.workspace_id().await?;
        let (id, _) = resolve_doc_for_write(ctx, &ws, path).await?;
        if row_id_of(path)?.is_none() {
            refuse_a_read_only_page(ctx, &ws, &id).await?;
        }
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
            lock: None,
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

    pub(crate) fn changes(&self) -> Vec<u8> {
        self.doc.transact().encode_state_as_update_v1(&self.before)
    }

    pub(crate) async fn push_step(&mut self, ctx: &Ctx) -> Result<usize> {
        let bytes = self.push(ctx).await?;
        self.before = self.doc.transact().state_vector();
        Ok(bytes)
    }

    pub(crate) async fn again(&self, ctx: &Ctx) -> Result<Self> {
        let mut fresh = Self::fetch(ctx, self.ws.clone(), self.id.clone()).await?;
        fresh.lock.clone_from(&self.lock);
        Ok(fresh)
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
    let found = find_doc(ctx, &ws, path).await?;
    let Some(document) = fetch_found_document(ctx, &ws, &found).await? else {
        return Ok(json!({"view_id": found.id, "name": found.name, "markdown": ""}));
    };
    let FoundDoc { id, name, tree, .. } = found;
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
    let found = find_doc(ctx, &ws, path).await?;
    let id = &found.id;
    let read = ctx
        .get(
            &format!("/api/workspace/v1/{ws}/collab/{id}/json"),
            &[("collab_type", COLLAB_TYPE_DOCUMENT.to_string())],
        )
        .await;
    match read {
        Ok(json) => Ok(json),
        Err(e) => {
            a_row_without_a_body(ctx, &ws, &found, e)
                .await
                .map_err(|e| not_a_doc(id, e))?;
            let row = found.row.as_deref().unwrap_or_default();
            Err(Error::Other(format!(
                "Row {row} has no body yet, so there is no JSON to give. `appf doc get row:{row}` prints it as an empty page; `appf doc append row:{row}` writes one."
            )))
        }
    }
}

pub(crate) async fn block_listing(
    ctx: &Ctx,
    path: &str,
    rows: fn(&Document) -> Vec<Value>,
) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let found = find_doc(ctx, &ws, path).await?;
    let id = &found.id;
    let Some(document) = fetch_found_document(ctx, &ws, &found).await? else {
        return Ok(json!({"view_id": id, "page_id": null, "blocks": [], "dangling_ids": []}));
    };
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
            .map(|r| {
                with_runs(
                    json!({"index": r.index, "id": r.id, "type": r.ty, "preview": r.preview}),
                    &r.text,
                )
            })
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
    let in_server_order: Option<Vec<Value>> = blocks.iter().map(server_order).collect();
    match in_server_order {
        Some(blocks) => send_to_the_append_endpoint(ctx, ws, page_id, blocks).await,
        None => write_by_document_edit(ctx, ws, page_id, blocks).await,
    }
}

async fn send_to_the_append_endpoint(
    ctx: &Ctx,
    ws: &str,
    page_id: &str,
    blocks: Vec<Value>,
) -> std::result::Result<usize, Stopped> {
    let total = blocks.len();
    for (written, block) in blocks.into_iter().enumerate() {
        let mut body = json!({ "blocks": [block] });
        if let Some(version) = ctx.client.collab_version(page_id) {
            body["version"] = json!(version);
        }
        ctx.send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{page_id}/append-block"),
            Some(body),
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

async fn write_by_document_edit(
    ctx: &Ctx,
    ws: &str,
    page_id: &str,
    blocks: Vec<Value>,
) -> std::result::Result<usize, Stopped> {
    let total = blocks.len();
    let after = |written: usize| {
        move |cause: Error| Stopped {
            written,
            total,
            cause,
        }
    };
    let mut open = OpenDoc::fetch(ctx, ws.to_string(), page_id.to_string())
        .await
        .map_err(after(0))?;
    for (written, block) in blocks.into_iter().enumerate() {
        let block: Block = serde_json::from_value(block)
            .map_err(Error::from)
            .map_err(after(written))?;
        insert_tree(&open.doc, &spec_of(&block), None).map_err(after(written))?;
        open.push_step(ctx).await.map_err(after(written))?;
    }
    Ok(total)
}

fn holds_blocks(block: &Value) -> bool {
    block
        .get("children")
        .and_then(Value::as_array)
        .is_some_and(|children| !children.is_empty())
}

fn in_server_order(mut block: Value) -> Option<Value> {
    let Some(children) = block.get_mut("children").and_then(Value::as_array_mut) else {
        return Some(block);
    };
    let written = std::mem::take(children)
        .into_iter()
        .map(in_server_order)
        .collect::<Option<Vec<Value>>>()?;
    let mut groups_last_first: Vec<Vec<Value>> = Vec::new();
    let mut group: Vec<Value> = Vec::new();
    for child in written {
        let closes_the_group = holds_blocks(&child);
        group.push(child);
        if closes_the_group {
            groups_last_first.push(std::mem::take(&mut group));
        }
    }
    if !group.is_empty() {
        if !groups_last_first.is_empty() {
            return None;
        }
        groups_last_first.push(group);
    }
    children.extend(groups_last_first.into_iter().rev().flatten());
    Some(block)
}

pub fn server_order(block: &Value) -> Option<Value> {
    in_server_order(block.clone())
}

fn parse_markdown(content: &str, smart_symbols: bool) -> Result<Vec<Value>> {
    if is_blank_text(content) {
        return Err(Error::Validation(
            "The content is empty. Give some Markdown: in the command, with --file, or on standard input.".into(),
        ));
    }
    let mut blocks = parse_content_to_blocks(content, "markdown").map_err(Error::Other)?;
    if smart_symbols {
        blocks_with_typed_symbols(&mut blocks);
    }
    Ok(blocks
        .into_iter()
        .map(serde_json::to_value)
        .collect::<std::result::Result<Vec<Value>, _>>()?)
}

pub async fn append(ctx: &Ctx, path: &str, content: &str) -> Result<Value> {
    append_with(ctx, path, content, AppendOptions::default()).await
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AppendOptions {
    pub smart_symbols: bool,
    pub notify: bool,
    pub replace_blank: bool,
}

pub async fn append_with(
    ctx: &Ctx,
    path: &str,
    content: &str,
    options: AppendOptions,
) -> Result<Value> {
    let mut blocks = parse_markdown(content, options.smart_symbols)?;
    let ws = ctx.workspace_id().await?;
    let (id, _) = resolve_doc_for_write(ctx, &ws, path).await?;
    if row_id_of(path)?.is_none() {
        refuse_a_read_only_page(ctx, &ws, &id).await?;
    }
    let mut mentions = Mentions::new(ctx, &ws, Some(&id));
    mentions.resolve_blocks(&mut blocks).await?;
    let text = ReadText {
        ws,
        blocks,
        mentions,
    };
    append_read_text(ctx, path, &id, text, options)
        .await
        .map_err(|failed| failed.error)
}

pub struct ReadText<'c> {
    ws: String,
    blocks: Vec<Value>,
    mentions: Mentions<'c>,
}

pub async fn read_row_body<'c>(ctx: &'c Ctx, markdown: &str) -> Result<Option<ReadText<'c>>> {
    if is_blank_text(markdown) {
        return Ok(None);
    }
    let mut blocks = parse_markdown(markdown, false)?;
    let ws = ctx.workspace_id().await?;
    let mut mentions = Mentions::new(ctx, &ws, None);
    mentions.resolve_blocks(&mut blocks).await?;
    Ok(Some(ReadText {
        ws,
        blocks,
        mentions,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyWritten {
    Nothing,
    Part,
    All,
}

#[derive(Debug)]
pub struct AppendFailed {
    pub written: BodyWritten,
    pub error: Error,
}

impl AppendFailed {
    fn before_writing(error: Error) -> Self {
        AppendFailed {
            written: BodyWritten::Nothing,
            error,
        }
    }
}

pub async fn write_row_body(
    ctx: &Ctx,
    row_id: &str,
    mut text: ReadText<'_>,
) -> std::result::Result<Value, AppendFailed> {
    let path = format!("{ROW_PREFIX}{row_id}");
    let (id, _) = resolve_doc_for_write(ctx, &text.ws, &path)
        .await
        .map_err(AppendFailed::before_writing)?;
    text.mentions.place_people(&id, &mut text.blocks);
    append_read_text(ctx, &path, &id, text, AppendOptions::default()).await
}

async fn append_read_text(
    ctx: &Ctx,
    path: &str,
    id: &str,
    text: ReadText<'_>,
    options: AppendOptions,
) -> std::result::Result<Value, AppendFailed> {
    let ReadText {
        ws,
        blocks,
        mentions,
    } = text;
    let ws = ws.as_str();
    let on_a_page = row_id_of(path)
        .map_err(AppendFailed::before_writing)?
        .is_none();
    let first_read = read_blank_lines(ctx, ws, id, options.replace_blank).await;
    let count = match append_blocks(ctx, ws, id, blocks).await {
        Ok(count) => count,
        Err(stopped) => {
            let written = if stopped.written > 0 {
                finish_a_part(ctx, ws, path, id, first_read).await;
                BodyWritten::Part
            } else {
                BodyWritten::Nothing
            };
            return Err(AppendFailed {
                written,
                error: stopped.into_error(),
            });
        }
    };
    mark_row_body_filled(ctx, ws, path)
        .await
        .map_err(|error| AppendFailed {
            written: BodyWritten::All,
            error,
        })?;
    let mut out = json!({"view_id": id, "block_count": count});
    if on_a_page {
        if let Some(warning) = mentions.tell_the_people_or_warn(None, options.notify).await {
            out["warning"] = json!(warning);
        }
    }
    if count == 0 {
        return Ok(out);
    }
    let (key, value) = match first_read {
        Ok(BlankLines::None) => return Ok(out),
        Ok(BlankLines::Keep(blanks)) => ("note", json!(kept_blank_lines(if on_a_page { id } else { path }, &blanks))),
        Ok(BlankLines::Replace(blanks)) => match remove_blank_above_content(ctx, ws, id, &blanks).await {
            Ok(removed) if removed.is_empty() => return Ok(out),
            Ok(_) if !options.replace_blank => ("replaced_empty_paragraph", json!(blanks[0])),
            Ok(removed) => ("replaced_blank_lines", json!(removed)),
            Err(e) => ("note", json!(format!(
                "The text was added, but the blank line(s) the page held (block {}) may still be above it. `appf doc rm-block` removes them. ({e})",
                blanks.join(", ")
            ))),
        },
        Err(e) => ("note", json!(format!(
            "The text was added, but the document could not be read first. If it held only an empty paragraph, that one is still above the text. ({e})"
        ))),
    };
    if let Some(map) = out.as_object_mut() {
        map.insert(key.into(), value);
    }
    Ok(out)
}

fn kept_blank_lines(document: &str, blanks: &[String]) -> String {
    format!(
        "The page held only {} blank line(s), and the text is below them. `appf doc rm-block {document} {}` removes them; next time `doc append --replace-blank` puts the text in their place.",
        blanks.len(),
        blanks.join(" ")
    )
}

async fn finish_a_part(ctx: &Ctx, ws: &str, path: &str, id: &str, first_read: Result<BlankLines>) {
    let _ = mark_row_body_filled(ctx, ws, path).await;
    if let Ok(BlankLines::Replace(blanks)) = first_read {
        let _ = remove_blank_above_content(ctx, ws, id, &blanks).await;
    }
}

enum BlankLines {
    None,
    Keep(Vec<String>),
    Replace(Vec<String>),
}

async fn read_blank_lines(
    ctx: &Ctx,
    ws: &str,
    id: &str,
    replace_blank: bool,
) -> Result<BlankLines> {
    let doc = fetch_collab_doc(&ctx.client, ws, id, COLLAB_TYPE_DOCUMENT).await?;
    let blanks = blank_lines_of_a_page_with_nothing_else(&doc)?;
    let is_a_new_page = blanks == [first_paragraph_id(id)];
    Ok(if blanks.is_empty() {
        BlankLines::None
    } else if replace_blank || is_a_new_page {
        BlankLines::Replace(blanks)
    } else {
        BlankLines::Keep(blanks)
    })
}

async fn remove_blank_above_content(
    ctx: &Ctx,
    ws: &str,
    id: &str,
    blanks: &[String],
) -> Result<Vec<String>> {
    let doc = fetch_collab_doc(&ctx.client, ws, id, COLLAB_TYPE_DOCUMENT).await?;
    let still_blank = match blank_state(&doc, blanks)? {
        BlankState::NoLongerBlankOnTop => return Ok(Vec::new()),
        BlankState::Alone => {
            return Err(Error::Other(
                "The server does not show the added blocks in the document yet.".into(),
            ))
        }
        BlankState::AboveOtherBlocks(still_blank) => still_blank,
    };
    let before = doc.transact().state_vector();
    edit::remove_blocks(&doc, &still_blank)?;
    push_web_update(&ctx.client, ws, id, COLLAB_TYPE_DOCUMENT, &doc, &before).await?;
    Ok(still_blank)
}

pub async fn save(ctx: &Ctx, parent: &str, title: &str, content: &str) -> Result<Value> {
    save_with(ctx, parent, title, content, false, false).await
}

pub async fn save_with(
    ctx: &Ctx,
    parent: &str,
    title: &str,
    content: &str,
    smart_symbols: bool,
    notify: bool,
) -> Result<Value> {
    if parent.trim_matches('/').is_empty() {
        return Err(Error::Validation(
            "Save needs a space or page as PARENT_PATH; a page made at the workspace root would become a space.".into(),
        ));
    }
    if title.trim().is_empty() {
        return Err(Error::Validation("The title is empty.".into()));
    }
    let mut blocks = parse_markdown(content, smart_symbols)?;
    let ws = ctx.workspace_id().await?;
    let view_id = uuid::Uuid::new_v4().to_string();
    let mut mentions = Mentions::new(ctx, &ws, Some(&view_id));
    mentions.resolve_blocks(&mut blocks).await?;
    let parent_id = ctx.resolve_view_or_workspace_id(&ws, parent).await?;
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
                "view_id": view_id,
                "collab_id": view_id,
            })),
        )
        .await?;
    let mut out = json!({"view_id": page["view_id"], "page": page, "block_count": count});
    if let Some(warning) = mentions.tell_the_people_or_warn(None, notify).await {
        out["warning"] = json!(warning);
    }
    Ok(out)
}

pub enum Source<'a> {
    Url(&'a str),
    File(&'a Path),
}

pub async fn upload(ctx: &Ctx, ws: &str, doc_id: &str, file: &Path) -> Result<(String, usize)> {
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
    Ok((url, content.len()))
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

pub(crate) fn width_value(width: f64) -> Value {
    if width.fract() == 0.0 && width <= u32::MAX as f64 {
        json!(width as u64)
    } else {
        json!(width)
    }
}

pub fn image_data(url: &str, uploaded: bool, width: Option<f64>) -> Value {
    let mut data =
        json!({"url": url, "align": "center", "image_type": if uploaded { 1 } else { 2 }});
    if let (Some(width), Some(map)) = (width, data.as_object_mut()) {
        map.insert("width".into(), width_value(width));
    }
    data
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MediaOptions<'a> {
    pub name: Option<&'a str>,
    pub index: Option<u32>,
    pub width: Option<f64>,
    pub keep_empty_start: bool,
}

pub async fn insert_media(
    ctx: &Ctx,
    path: &str,
    ty: &str,
    source: Source<'_>,
    options: MediaOptions<'_>,
) -> Result<Value> {
    let MediaOptions {
        name,
        index,
        width,
        keep_empty_start,
    } = options;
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
        Source::Url(url) => image_data(url, false, width),
        Source::File(file) => {
            let (url, size) = upload(ctx, &open.ws, &open.id, file).await?;
            if ty == "video" {
                video_data(&url, &name, Some(size))
            } else {
                image_data(&url, true, width)
            }
        }
    };
    let spec = BlockSpec::bare(ty, data);
    let (block_id, at, blank) =
        insert_in_place_of_blank_start(&open.doc, &open.id, &spec, index, keep_empty_start)?;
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
    let open = OpenDoc::to_change(ctx, path).await?;
    let removed = edit::remove_blocks(&open.doc, ids)?;
    let bytes = open.push(ctx).await?;
    Ok(json!({"view_id": open.id, "removed": removed, "update_bytes": bytes}))
}
