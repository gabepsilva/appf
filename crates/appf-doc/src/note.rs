use std::collections::HashMap;

use appf_core::client::path_segment;
use appf_core::collab::{BlockEntry, Document};
use appf_core::ctx::view_names;
use appf_core::markdown::parse_content_to_blocks;
use appf_core::mention_lookup::Mentions;
use appf_core::output::{print_json, print_table, str_field, term_safe, term_safe_line};
use appf_core::render::{document_to_markdown_with_names, names_other_views};
use appf_core::symbols::blocks_with_typed_symbols;
use appf_core::{Ctx, Error, Method, Result};
use clap::Subcommand;
use serde_json::{json, Map, Value};

use crate::Input;

const PAGE_SIZE: usize = 100;
const UNTITLED: &str = "Untitled";
const SEARCH_UNAVAILABLE: i64 = 1054;

#[derive(Debug, Subcommand)]
pub enum NoteCmd {
    #[command(about = "List the quick notes, the newest first: id, last change and title")]
    List,
    #[command(
        about = "List the quick notes that hold a text, as Search Quick Notes of the web app does"
    )]
    Search {
        #[arg(
            allow_hyphen_values = true,
            help = "The text to look for; the server matches it as written, capitals too"
        )]
        text: String,
    },
    #[command(about = "Print a quick note as Markdown")]
    Get {
        #[arg(help = "The id of the note, from `appf note list`")]
        id: String,
    },
    #[command(about = "Write a new quick note from Markdown and print its id")]
    Add {
        #[command(flatten)]
        input: Input,
    },
    #[command(about = "Replace the text of a quick note with Markdown")]
    Set {
        #[arg(help = "The id of the note")]
        id: String,
        #[command(flatten)]
        input: Input,
    },
    #[command(about = "Delete a quick note for good")]
    Rm {
        #[arg(help = "The id of the note")]
        id: String,
        #[arg(
            long,
            help = "Confirm the delete: a deleted note cannot be brought back"
        )]
        yes: bool,
    },
}

pub fn note_blocks(blocks: Vec<Value>) -> Vec<Value> {
    blocks.into_iter().map(note_block).collect()
}

fn note_block(block: Value) -> Value {
    let mut data = block.get("data").cloned().unwrap_or(Value::Null);
    let delta = data.as_object_mut().and_then(|data| data.remove("delta"));
    let children = block
        .get("children")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Map::new();
    out.insert(
        "type".into(),
        block.get("type").cloned().unwrap_or(json!("paragraph")),
    );
    if data.as_object().is_some_and(|data| !data.is_empty()) {
        out.insert("data".into(), data);
    }
    if let Some(delta) = delta {
        out.insert("delta".into(), delta);
    }
    out.insert("children".into(), Value::Array(note_blocks(children)));
    Value::Object(out)
}

pub fn note_document(blocks: &[Value]) -> Document {
    let mut document = Document {
        page_id: "note".into(),
        blocks: HashMap::new(),
        children_map: HashMap::new(),
        text_map: HashMap::new(),
    };
    document.blocks.insert(
        "note".into(),
        BlockEntry {
            ty: "page".into(),
            data: json!({}),
            children: "note-children".into(),
            external_id: None,
        },
    );
    let mut next = 0usize;
    let children = add_blocks(&mut document, blocks, &mut next);
    document
        .children_map
        .insert("note-children".into(), children);
    document
}

fn add_blocks(document: &mut Document, blocks: &[Value], next: &mut usize) -> Vec<String> {
    let mut ids = Vec::with_capacity(blocks.len());
    for block in blocks {
        let id = format!("b{next}");
        *next += 1;
        let mut data = match block.get("data") {
            Some(Value::Object(data)) => data.clone(),
            _ => Map::new(),
        };
        if let Some(delta) = block.get("delta") {
            data.insert("delta".into(), delta.clone());
        }
        let children = block
            .get("children")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let child_ids = add_blocks(document, children, next);
        let children_key = format!("{id}-children");
        document
            .children_map
            .insert(children_key.clone(), child_ids);
        document.blocks.insert(
            id.clone(),
            BlockEntry {
                ty: str_field(block, "type", "paragraph").to_string(),
                data: Value::Object(data),
                children: children_key,
                external_id: None,
            },
        );
        ids.push(id);
    }
    ids
}

fn note_of(note: &Value) -> Document {
    let blocks = note
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    note_document(blocks)
}

pub fn note_markdown(note: &Value, names: &HashMap<String, String>) -> String {
    document_to_markdown_with_names(&note_of(note), None, names)
}

async fn names_for(ctx: &Ctx, ws: &str, note: &Value) -> HashMap<String, String> {
    if !names_other_views(&note_of(note)) {
        return HashMap::new();
    }
    match ctx.folder_tree(ws).await {
        Ok(tree) => view_names(&tree),
        Err(_) => HashMap::new(),
    }
}

pub fn note_title(note: &Value) -> String {
    let first = note
        .get("data")
        .and_then(Value::as_array)
        .and_then(|blocks| blocks.first());
    let text: String = first
        .and_then(|block| block.get("delta"))
        .and_then(Value::as_array)
        .map(|ops| {
            ops.iter()
                .filter_map(|op| op.get("insert").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        UNTITLED.to_string()
    } else {
        line.to_string()
    }
}

fn notes_path(ws: &str) -> String {
    format!("/api/workspace/{ws}/quick-note")
}

fn note_path(ws: &str, id: &str) -> Result<String> {
    Ok(format!("{}/{}", notes_path(ws), path_segment(id)?))
}

pub async fn all_notes(ctx: &Ctx, ws: &str) -> Result<Vec<Value>> {
    notes_holding(ctx, ws, None).await
}

pub async fn notes_holding(ctx: &Ctx, ws: &str, text: Option<&str>) -> Result<Vec<Value>> {
    let mut notes = Vec::new();
    loop {
        let mut query = vec![
            ("offset", notes.len().to_string()),
            ("limit", PAGE_SIZE.to_string()),
        ];
        if let Some(text) = text {
            query.push(("search_term", text.to_string()));
        }
        let page = ctx
            .get(&notes_path(ws), &query)
            .await
            .map_err(search_unavailable)?;
        let found = page
            .get("quick_notes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let more = page.get("has_more").and_then(Value::as_bool) == Some(true);
        let empty = found.is_empty();
        notes.extend(found);
        if !more || empty {
            return Ok(notes);
        }
    }
}

fn search_unavailable(error: Error) -> Error {
    match error {
        Error::Api {
            code: Some(SEARCH_UNAVAILABLE),
            ..
        } => Error::Other(
            "The server cannot search quick notes now: its search service (appflowy_search) \
             does not answer. `appf note list` lists them all."
                .into(),
        ),
        other => other,
    }
}

async fn find_note(ctx: &Ctx, ws: &str, id: &str) -> Result<Value> {
    all_notes(ctx, ws)
        .await?
        .into_iter()
        .find(|note| str_field(note, "id", "").eq_ignore_ascii_case(id))
        .ok_or_else(|| {
            Error::Validation(format!(
                "There is no quick note {id}. `appf note list` shows their ids."
            ))
        })
}

async fn blocks_of(ctx: &Ctx, ws: &str, input: &Input) -> Result<Vec<Value>> {
    let content = input.read()?;
    if content.trim().is_empty() {
        return Err(Error::Validation(
            "The note is empty. Give --content, --file, or text on standard input.".into(),
        ));
    }
    let mut blocks = parse_content_to_blocks(&content, "markdown").map_err(Error::Other)?;
    if input.smart_symbols {
        blocks_with_typed_symbols(&mut blocks);
    }
    let mut blocks = blocks
        .into_iter()
        .map(serde_json::to_value)
        .collect::<std::result::Result<Vec<Value>, _>>()?;
    Mentions::new(ctx, ws, None)
        .resolve_blocks(&mut blocks)
        .await?;
    Ok(note_blocks(blocks))
}

pub async fn run_note(ctx: &Ctx, cmd: NoteCmd) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    match cmd {
        NoteCmd::List => list(ctx, all_notes(ctx, &ws).await?),
        NoteCmd::Search { text } => {
            if text.trim().is_empty() {
                return Err(Error::Validation(
                    "Give a text to look for. `appf note list` lists every note.".into(),
                ));
            }
            list(ctx, notes_holding(ctx, &ws, Some(&text)).await?)
        }
        NoteCmd::Get { id } => {
            let note = find_note(ctx, &ws, &id).await?;
            if ctx.json {
                print_json(&note);
            } else {
                let names = names_for(ctx, &ws, &note).await;
                print!("{}", term_safe(&note_markdown(&note, &names)));
            }
            Ok(())
        }
        NoteCmd::Add { input } => {
            let blocks = blocks_of(ctx, &ws, &input).await?;
            let id = add_note(ctx, &ws, blocks.clone()).await?;
            if ctx.json {
                let saved = find_note(ctx, &ws, &id)
                    .await
                    .unwrap_or_else(|_| json!({"id": id, "data": blocks}));
                print_json(&saved);
            } else {
                println!("{}", term_safe_line(&id));
            }
            Ok(())
        }
        NoteCmd::Set { id, input } => {
            let note = find_note(ctx, &ws, &id).await?;
            let id = str_field(&note, "id", &id).to_string();
            let blocks = blocks_of(ctx, &ws, &input).await?;
            ctx.send(
                Method::PUT,
                &note_path(&ws, &id)?,
                Some(json!({"data": blocks})),
            )
            .await?;
            done(ctx, &id, "Changed")
        }
        NoteCmd::Rm { id, yes } => {
            if !yes {
                return Err(Error::Validation(
                    "Deleting a quick note cannot be undone. Add --yes to delete it.".into(),
                ));
            }
            let note = find_note(ctx, &ws, &id).await?;
            let id = str_field(&note, "id", &id).to_string();
            ctx.send(Method::DELETE, &note_path(&ws, &id)?, None)
                .await?;
            done(ctx, &id, "Deleted")
        }
    }
}

fn empty_note() -> Value {
    json!([{"type": "paragraph", "delta": [{"insert": ""}], "children": []}])
}

async fn add_note(ctx: &Ctx, ws: &str, blocks: Vec<Value>) -> Result<String> {
    let note = ctx
        .send(
            Method::POST,
            &notes_path(ws),
            Some(json!({"data": empty_note()})),
        )
        .await?;
    let id = str_field(&note, "id", "").to_string();
    if id.is_empty() {
        return Err(Error::Other(
            "The server made the quick note but sent back no id.".into(),
        ));
    }
    let path = note_path(ws, &id)?;
    if let Err(error) = ctx
        .send(Method::PUT, &path, Some(json!({"data": blocks})))
        .await
    {
        return Err(match ctx.send(Method::DELETE, &path, None).await {
            Ok(_) => error,
            Err(_) => left_empty(error, &id),
        });
    }
    Ok(id)
}

fn left_empty(error: Error, id: &str) -> Error {
    let left =
        format!("An empty quick note {id} may be left: `appf note rm {id} --yes` deletes it.");
    match error {
        Error::Api {
            message,
            status,
            code,
        } => Error::Api {
            message: format!("{message}. {left}"),
            status,
            code,
        },
        other => Error::Other(format!("{other}. {left}")),
    }
}

fn done(ctx: &Ctx, id: &str, what: &str) -> Result<()> {
    if ctx.json {
        print_json(&json!({"id": id}));
    } else {
        println!("{what} quick note {}", term_safe_line(id));
    }
    Ok(())
}

fn list(ctx: &Ctx, notes: Vec<Value>) -> Result<()> {
    if ctx.json {
        print_json(&Value::Array(notes));
        return Ok(());
    }
    if notes.is_empty() {
        println!("(no quick notes)");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = notes
        .iter()
        .map(|note| {
            vec![
                str_field(note, "id", "?").to_string(),
                str_field(note, "last_updated_at", "-").to_string(),
                term_safe_line(&note_title(note)),
            ]
        })
        .collect();
    print_table(&["ID", "CHANGED", "TITLE"], &rows);
    Ok(())
}
