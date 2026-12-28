use std::collections::BTreeMap;
use std::sync::Arc;

use appf_core::output::{print_json, print_table, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Value};
use yrs::types::text::YChange;
use yrs::types::Attrs;
use yrs::{Any, GetString, Map, MapRef, Out, ReadTxn, Text, TextRef, Transact};

use crate::edit::{map_str, parts, Parts};
use crate::ops::{self, OpenDoc};

pub const COMMENT_IDS_KEY: &str = "comment-ids";

const PAGE_SIZE: u32 = 100;

#[derive(Debug, Subcommand)]
pub enum CommentCmd {
    #[command(
        about = "List the comments of a page, as the web app's Comments panel shows them",
        visible_alias = "ls"
    )]
    List {
        #[arg(help = crate::PATH_HELP)]
        path: String,
        #[arg(
            long,
            value_enum,
            default_value_t = Show::Open,
            help = "Which threads, as the filter of the web app's panel"
        )]
        show: Show,
    },
    #[command(about = "Comment on the text of a block, or on a piece of it, as the web app does")]
    Add(AddCommentArgs),
    #[command(about = "Reply to a comment; the reply goes at the end of its thread")]
    Reply {
        #[arg(help = crate::PATH_HELP)]
        path: String,
        #[arg(
            value_name = "COMMENT_ID",
            help = "The comment to answer, as `appf doc comment list` shows it"
        )]
        comment_id: String,
        #[arg(
            value_name = "TEXT",
            allow_hyphen_values = true,
            help = "The text of the reply"
        )]
        content: String,
    },
    #[command(about = "Mark a thread resolved, or open it again with --reopen")]
    Resolve {
        #[arg(help = crate::PATH_HELP)]
        path: String,
        #[arg(
            value_name = "COMMENT_ID",
            help = "The first comment of the thread, as `appf doc comment list` shows it"
        )]
        comment_id: String,
        #[arg(long, help = "Open the thread again")]
        reopen: bool,
    },
    #[command(
        about = "Delete a comment. Deleting the first comment of a thread also takes its mark off the text",
        visible_alias = "rm"
    )]
    Delete {
        #[arg(help = crate::PATH_HELP)]
        path: String,
        #[arg(value_name = "COMMENT_ID", help = "The comment to delete")]
        comment_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Show {
    #[value(help = "The threads not resolved")]
    Open,
    #[value(help = "The resolved threads")]
    Resolved,
    #[value(help = "Both")]
    All,
}

#[derive(Debug, Clone, Args)]
pub struct AddCommentArgs {
    #[arg(help = crate::PATH_HELP)]
    pub path: String,
    #[arg(
        value_name = "BLOCK_ID",
        allow_hyphen_values = true,
        help = "The block to comment on, as `appf doc blocks` shows it"
    )]
    pub block_id: String,
    #[arg(
        value_name = "TEXT",
        allow_hyphen_values = true,
        help = "The text of the comment"
    )]
    pub content: String,
    #[arg(
        long,
        value_name = "WORDS",
        allow_hyphen_values = true,
        help = "The piece of the block's text to comment on. Default: all its text"
    )]
    pub on: Option<String>,
    #[arg(
        long,
        value_name = "N",
        default_value_t = 1,
        value_parser = clap::value_parser!(u32).range(1..),
        requires = "on",
        help = "With --on: which time the words appear in the block, 1 is the first"
    )]
    pub nth: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub block_id: String,
    pub quoted: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub len: u32,
    pub quoted: String,
}

fn comment_url(ws: &str, view_id: &str) -> String {
    format!("/api/workspace/{ws}/document/{view_id}/inline-comment")
}

fn text_of_block(p: &Parts, txn: &impl ReadTxn, block_id: &str) -> Result<(TextRef, String)> {
    let block: MapRef = match p.blocks.get(txn, block_id) {
        Some(Out::YMap(block)) => block,
        _ => {
            return Err(Error::Validation(format!(
            "Block {block_id} is not in this document. Run `appf doc blocks --all` to see the ids."
        )))
        }
    };
    let ty = map_str(&block, txn, "ty").unwrap_or_default();
    if ty == "code" {
        return Err(Error::Validation(
            "A code block takes no comment, as in the web app. Comment on a block of text.".into(),
        ));
    }
    let text = map_str(&block, txn, "external_id")
        .filter(|key| !key.is_empty())
        .and_then(|key| p.text_map.as_ref()?.get(txn, &key));
    match text {
        Some(Out::YText(text)) => {
            let plain = text.get_string(txn);
            Ok((text, plain))
        }
        _ => Err(Error::Validation(format!(
            "Block {block_id} is a `{ty}` block with no text. A comment goes on text, as in the web app."
        ))),
    }
}

pub fn find_span(plain: &str, on: Option<&str>, nth: u32) -> Result<Span> {
    let (start, quoted) = match on {
        None => (0, plain.to_string()),
        Some("") => return Err(Error::Validation("--on needs some words.".into())),
        Some(words) => {
            let nth = usize::try_from(nth.max(1)).unwrap_or(usize::MAX);
            match plain.match_indices(words).nth(nth - 1) {
                Some((start, found)) => (start, found.to_string()),
                None => {
                    let times = plain.matches(words).count();
                    return Err(Error::Validation(if times == 0 {
                        format!("The block's text does not hold '{words}'. Its text is '{plain}'.")
                    } else {
                        format!("'{words}' is {times} time(s) in the block's text, not {nth}.")
                    }));
                }
            }
        }
    };
    if quoted.trim().is_empty() {
        return Err(Error::Validation(
            "There is no text to comment on: the web app comments on text, not on spaces or an empty block.".into(),
        ));
    }
    let as_u32 = |n: usize| {
        u32::try_from(n).map_err(|_| Error::Validation("The block's text is too long.".into()))
    };
    Ok(Span {
        start: as_u32(start)?,
        len: as_u32(quoted.len())?,
        quoted,
    })
}

fn ids_of(attributes: Option<&Attrs>) -> Vec<String> {
    match attributes.and_then(|a| a.get(COMMENT_IDS_KEY)) {
        Some(Any::Array(ids)) => ids
            .iter()
            .filter_map(|id| match id {
                Any::String(s) if !s.is_empty() => Some(s.to_string()),
                _ => None,
            })
            .collect(),
        Some(Any::String(s)) if !s.is_empty() => vec![s.to_string()],
        _ => Vec::new(),
    }
}

fn ids_value(ids: &[String]) -> Any {
    if ids.is_empty() {
        Any::Null
    } else {
        Any::Array(
            ids.iter()
                .map(|id| Any::String(id.as_str().into()))
                .collect(),
        )
    }
}

struct Piece {
    start: u32,
    len: u32,
    ids: Vec<String>,
    text: String,
}

fn pieces(text: &TextRef, txn: &impl ReadTxn) -> Vec<Piece> {
    let mut at = 0u32;
    text.diff(txn, YChange::identity)
        .into_iter()
        .map(|piece| {
            let s = piece.insert.to_string(txn);
            let len = u32::try_from(s.len()).unwrap_or(u32::MAX);
            let out = Piece {
                start: at,
                len,
                ids: ids_of(piece.attributes.as_deref()),
                text: s,
            };
            at = at.saturating_add(len);
            out
        })
        .collect()
}

fn format_ids(text: &TextRef, txn: &mut yrs::TransactionMut, start: u32, len: u32, ids: &[String]) {
    let attrs: Attrs = [(Arc::<str>::from(COMMENT_IDS_KEY), ids_value(ids))]
        .into_iter()
        .collect();
    text.format(txn, start, len, attrs);
}

pub fn add_anchor(
    doc: &yrs::Doc,
    block_id: &str,
    on: Option<&str>,
    nth: u32,
    comment_id: &str,
) -> Result<Span> {
    let p = parts(doc)?;
    let (text, span) = {
        let txn = doc.transact();
        let (text, plain) = text_of_block(&p, &txn, block_id)?;
        (text, find_span(&plain, on, nth)?)
    };
    let end = span.start + span.len;
    let mut txn = doc.transact_mut();
    let found = pieces(&text, &txn);
    for piece in found.iter().rev() {
        let from = piece.start.max(span.start);
        let to = (piece.start + piece.len).min(end);
        if to <= from {
            continue;
        }
        let mut ids = piece.ids.clone();
        if !ids.iter().any(|id| id == comment_id) {
            ids.push(comment_id.to_string());
        }
        format_ids(&text, &mut txn, from, to - from, &ids);
    }
    Ok(span)
}

fn all_texts(p: &Parts, txn: &impl ReadTxn) -> Vec<(String, TextRef)> {
    p.blocks
        .iter(txn)
        .filter_map(|(id, block)| {
            let Out::YMap(block) = block else { return None };
            let key = map_str(&block, txn, "external_id").filter(|k| !k.is_empty())?;
            match p.text_map.as_ref()?.get(txn, &key) {
                Some(Out::YText(text)) => Some((id.to_string(), text)),
                _ => None,
            }
        })
        .collect()
}

pub fn remove_anchor(doc: &yrs::Doc, comment_id: &str) -> Result<bool> {
    let p = parts(doc)?;
    let texts = {
        let txn = doc.transact();
        all_texts(&p, &txn)
    };
    let mut txn = doc.transact_mut();
    let mut changed = false;
    for (_, text) in texts {
        for piece in pieces(&text, &txn).iter().rev() {
            if piece.ids.iter().any(|id| id == comment_id) {
                let rest: Vec<String> = piece
                    .ids
                    .iter()
                    .filter(|id| *id != comment_id)
                    .cloned()
                    .collect();
                format_ids(&text, &mut txn, piece.start, piece.len, &rest);
                changed = true;
            }
        }
    }
    Ok(changed)
}

pub fn anchors(doc: &yrs::Doc) -> Result<BTreeMap<String, Anchor>> {
    let p = parts(doc)?;
    let txn = doc.transact();
    let mut found: BTreeMap<String, Anchor> = BTreeMap::new();
    for (block_id, text) in all_texts(&p, &txn) {
        for piece in pieces(&text, &txn) {
            for id in piece.ids {
                found
                    .entry(id)
                    .and_modify(|a| a.quoted.push_str(&piece.text))
                    .or_insert_with(|| Anchor {
                        block_id: block_id.clone(),
                        quoted: piece.text.clone(),
                    });
            }
        }
    }
    Ok(found)
}

pub async fn fetch_comments(ctx: &Ctx, ws: &str, view_id: &str) -> Result<Vec<Value>> {
    let mut comments = Vec::new();
    let mut offset = 0u64;
    loop {
        let page = ctx
            .get(
                &comment_url(ws, view_id),
                &[
                    ("limit", PAGE_SIZE.to_string()),
                    ("offset", offset.to_string()),
                ],
            )
            .await?;
        if let Some(list) = page.get("comments").and_then(Value::as_array) {
            comments.extend(list.iter().cloned());
        }
        let more = page
            .get("has_more")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        match page.get("next_offset").and_then(Value::as_u64) {
            Some(next) if more && next > offset => offset = next,
            _ => return Ok(comments),
        }
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn find_comment<'a>(comments: &'a [Value], id: &str) -> Result<&'a Value> {
    match comments.iter().find(|c| str_of(c, "comment_id") == id) {
        Some(c) if is_true(c, "is_deleted") => Err(Error::Validation(format!(
            "Comment {id} was deleted."
        ))),
        Some(c) => Ok(c),
        None => Err(Error::Validation(format!(
            "No comment {id} on this page. Run `appf doc comment list <PATH> --show all` to see the ids."
        ))),
    }
}

fn checked_content(content: &str) -> Result<&str> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        Err(Error::Validation("The comment has no text.".into()))
    } else {
        Ok(trimmed)
    }
}

fn is_true(c: &Value, key: &str) -> bool {
    c.get(key) == Some(&Value::Bool(true))
}

fn created(c: &Value) -> &str {
    str_of(c, "created_at")
}

pub fn threads(comments: &[Value], anchors: &BTreeMap<String, Anchor>, show: Show) -> Vec<Value> {
    let mut roots: Vec<&Value> = comments
        .iter()
        .filter(|c| str_of(c, "reply_comment_id").is_empty() && !is_true(c, "is_deleted"))
        .filter(|c| anchors.contains_key(str_of(c, "comment_id")))
        .filter(|c| match show {
            Show::Open => !is_true(c, "is_resolved"),
            Show::Resolved => is_true(c, "is_resolved"),
            Show::All => true,
        })
        .collect();
    roots.sort_by(|a, b| created(b).cmp(created(a)));
    roots
        .into_iter()
        .map(|root| {
            let id = str_of(root, "comment_id");
            let anchor = anchors.get(id);
            let mut replies: Vec<&Value> = comments
                .iter()
                .filter(|c| str_of(c, "reply_comment_id") == id && !is_true(c, "is_deleted"))
                .collect();
            replies.sort_by(|a, b| created(a).cmp(created(b)));
            let mut thread = entry(root);
            if let Some(map) = thread.as_object_mut() {
                map.insert(
                    "block_id".into(),
                    json!(anchor.map(|a| a.block_id.as_str())),
                );
                map.insert(
                    "quoted_text".into(),
                    json!(anchor.map(|a| a.quoted.as_str())),
                );
                map.insert("is_resolved".into(), json!(is_true(root, "is_resolved")));
                map.insert(
                    "replies".into(),
                    Value::Array(replies.into_iter().map(entry).collect()),
                );
            }
            thread
        })
        .collect()
}

fn entry(c: &Value) -> Value {
    json!({
        "comment_id": str_of(c, "comment_id"),
        "author": c.get("user").and_then(|u| u.get("name")).and_then(Value::as_str),
        "content": str_of(c, "content"),
        "created_at": created(c),
    })
}

pub async fn list(ctx: &Ctx, path: &str, show: Show) -> Result<Value> {
    let open = OpenDoc::existing(ctx, path).await?;
    let comments = fetch_comments(ctx, &open.ws, &open.id).await?;
    let anchors = anchors(&open.doc)?;
    Ok(json!({"view_id": open.id, "threads": threads(&comments, &anchors, show)}))
}

async fn push_mark(ctx: &Ctx, open: &OpenDoc, comment_id: &str) -> Result<()> {
    match open.push(ctx).await {
        Err(e) if e.is_refused() => ctx
            .send(
                Method::PUT,
                &format!("{}/anchor", comment_url(&open.ws, &open.id)),
                Some(json!({"comment_id": comment_id, "doc_state": open.changes()})),
            )
            .await
            .map(|_| ()),
        pushed => pushed.map(|_| ()),
    }
}

pub async fn add(ctx: &Ctx, args: &AddCommentArgs) -> Result<Value> {
    let content = checked_content(&args.content)?;
    let open = OpenDoc::to_mark(ctx, &args.path).await?;
    {
        let p = parts(&open.doc)?;
        let txn = open.doc.transact();
        let (_, plain) = text_of_block(&p, &txn, &args.block_id)?;
        find_span(&plain, args.on.as_deref(), args.nth)?;
    }
    let url = comment_url(&open.ws, &open.id);
    let created = ctx
        .send(
            Method::POST,
            &format!("{url}/v2"),
            Some(json!({
                "content": content,
                "block_id": args.block_id,
                "mentioned_user_uuids": [],
            })),
        )
        .await?;
    let comment_id = str_of(&created, "comment_id").to_string();
    if comment_id.is_empty() {
        return Err(Error::Other(
            "The server made the comment but did not give its id. Run `appf doc comment list <PATH>` to see it.".into(),
        ));
    }
    let marked = add_anchor(
        &open.doc,
        &args.block_id,
        args.on.as_deref(),
        args.nth,
        &comment_id,
    );
    let pushed = match marked {
        Ok(_) => push_mark(ctx, &open, &comment_id).await,
        Err(e) => Err(e),
    };
    if let Err(e) = pushed {
        let deleted = ctx
            .send(
                Method::DELETE,
                &url,
                Some(json!({"comment_id": comment_id})),
            )
            .await;
        return Err(Error::Other(match deleted {
            Ok(_) => {
                format!("The comment could not be put on the text, so it was deleted again: {e}")
            }
            Err(why) => format!(
                "The comment could not be put on the text: {e}. It could not be deleted again either: \
                 {why}. So comment {comment_id} is still on the server, but no page shows it. \
                 Delete it with `appf doc comment delete <PATH> {comment_id}`."
            ),
        }));
    }
    let span = {
        let anchors = anchors(&open.doc)?;
        anchors
            .get(&comment_id)
            .map(|a| a.quoted.clone())
            .unwrap_or_default()
    };
    Ok(json!({
        "view_id": open.id, "comment_id": comment_id, "block_id": args.block_id,
        "quoted_text": span,
    }))
}

pub async fn reply(ctx: &Ctx, path: &str, comment_id: &str, content: &str) -> Result<Value> {
    let content = checked_content(content)?;
    let ws = ctx.workspace_id().await?;
    let (view_id, _) = ops::resolve_doc(ctx, &ws, path).await?;
    let comments = fetch_comments(ctx, &ws, &view_id).await?;
    let target = find_comment(&comments, comment_id)?;
    let root = match target.get("reply_comment_id").and_then(Value::as_str) {
        Some(parent) if !parent.is_empty() => find_comment(&comments, parent)?,
        _ => target,
    };
    if root.get("is_resolved") == Some(&Value::Bool(true)) {
        return Err(Error::Validation(format!(
            "The thread of {comment_id} is resolved, and the web app takes no reply to it. Open it again with `appf doc comment resolve <PATH> {} --reopen`.",
            str_of(root, "comment_id")
        )));
    }
    let root_id = str_of(root, "comment_id");
    let mut body = json!({
        "content": content,
        "reply_comment_id": root_id,
        "mentioned_user_uuids": [],
    });
    if let (Some(block), Some(map)) = (
        root.get("block_id").and_then(Value::as_str),
        body.as_object_mut(),
    ) {
        map.insert("block_id".into(), json!(block));
    }
    let created = ctx
        .send(
            Method::POST,
            &format!("{}/v2", comment_url(&ws, &view_id)),
            Some(body),
        )
        .await?;
    Ok(json!({
        "view_id": view_id, "comment_id": created.get("comment_id"), "reply_to": root_id,
    }))
}

pub async fn resolve(ctx: &Ctx, path: &str, comment_id: &str, resolved: bool) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let (view_id, _) = ops::resolve_doc(ctx, &ws, path).await?;
    let comments = fetch_comments(ctx, &ws, &view_id).await?;
    let target = find_comment(&comments, comment_id)?;
    if let Some(parent) = target
        .get("reply_comment_id")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
    {
        return Err(Error::Validation(format!(
            "{comment_id} is a reply. A whole thread is resolved: give its first comment, {parent}."
        )));
    }
    ctx.send(
        Method::PUT,
        &format!("{}/resolve", comment_url(&ws, &view_id)),
        Some(json!({"comment_id": comment_id, "is_resolved": resolved})),
    )
    .await?;
    Ok(json!({"view_id": view_id, "comment_id": comment_id, "is_resolved": resolved}))
}

pub async fn delete(ctx: &Ctx, path: &str, comment_id: &str) -> Result<Value> {
    let open = OpenDoc::to_mark(ctx, path).await?;
    let comments = fetch_comments(ctx, &open.ws, &open.id).await?;
    find_comment(&comments, comment_id)?;
    ctx.send(
        Method::DELETE,
        &comment_url(&open.ws, &open.id),
        Some(json!({"comment_id": comment_id})),
    )
    .await?;
    let unmarked = remove_anchor(&open.doc, comment_id)?;
    if unmarked {
        push_mark(ctx, &open, comment_id).await?;
    }
    Ok(json!({"view_id": open.id, "comment_id": comment_id, "mark_removed": unmarked}))
}

fn print_threads(out: &Value) {
    let threads = out.get("threads").and_then(Value::as_array);
    let mut rows = Vec::new();
    for thread in threads.into_iter().flatten() {
        let status = if thread["is_resolved"] == true {
            "resolved"
        } else {
            "open"
        };
        let line = |c: &Value, first: bool| {
            let text = str_of(c, "content").to_string();
            vec![
                str_of(c, "comment_id").to_string(),
                if first {
                    status.to_string()
                } else {
                    "reply".to_string()
                },
                if first {
                    str_of(thread, "block_id").to_string()
                } else {
                    String::new()
                },
                if first {
                    str_of(thread, "quoted_text").to_string()
                } else {
                    String::new()
                },
                c.get("author")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                text,
            ]
        };
        rows.push(line(thread, true));
        for reply in thread["replies"].as_array().into_iter().flatten() {
            rows.push(line(reply, false));
        }
    }
    if rows.is_empty() {
        println!("(no comments)");
    } else {
        print_table(
            &["COMMENT ID", "STATUS", "BLOCK", "ON", "BY", "TEXT"],
            &rows,
        );
    }
}

pub async fn run(ctx: &Ctx, cmd: CommentCmd) -> Result<()> {
    let out = match cmd {
        CommentCmd::List { path, show } => {
            let out = list(ctx, &path, show).await?;
            if !ctx.json {
                print_threads(&out);
                return Ok(());
            }
            out
        }
        CommentCmd::Add(args) => add(ctx, &args).await?,
        CommentCmd::Reply {
            path,
            comment_id,
            content,
        } => reply(ctx, &path, &comment_id, &content).await?,
        CommentCmd::Resolve {
            path,
            comment_id,
            reopen,
        } => resolve(ctx, &path, &comment_id, !reopen).await?,
        CommentCmd::Delete { path, comment_id } => delete(ctx, &path, &comment_id).await?,
    };
    if ctx.json {
        print_json(&out);
    } else {
        println!("{}", term_safe_line(&summary(&out)));
    }
    Ok(())
}

fn summary(out: &Value) -> String {
    let id = str_of(out, "comment_id");
    if let Some(quoted) = out.get("quoted_text").and_then(Value::as_str) {
        return format!(
            "Added comment {id} on '{quoted}' in block {}.",
            str_of(out, "block_id")
        );
    }
    if let Some(to) = out.get("reply_to").and_then(Value::as_str) {
        return format!("Added reply {id} to {to}.");
    }
    if let Some(resolved) = out.get("is_resolved").and_then(Value::as_bool) {
        return if resolved {
            format!("Resolved {id}.")
        } else {
            format!("Opened {id} again.")
        };
    }
    format!("Deleted comment {id}.")
}
