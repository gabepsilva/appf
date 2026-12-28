use std::collections::BTreeMap;

use appf_core::{Error, Result};
use serde_json::{json, Value};
use yrs::types::ToJson;
use yrs::{Any, Doc, In, Map, MapPrelim, MapRef, Number, Out, ReadTxn, Transact};

const ROOT: &str = "data";
const ROW: &str = "data";
const COMMENTS: &str = "comment";

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Show {
    #[value(help = "The threads not resolved, as the row page shows them")]
    Open,
    #[value(help = "The resolved threads")]
    Resolved,
    #[value(help = "Both, as the Feed view shows them")]
    All,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Comment {
    pub id: String,
    pub parent: String,
    pub content: String,
    pub author: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub resolved: bool,
    pub reactions: BTreeMap<String, Vec<String>>,
    pub attachments: Vec<Value>,
    pub raw: Value,
}

impl Comment {
    fn from_raw(raw: Value) -> Comment {
        let text = |key: &str| match raw.get(key) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(number)) => number.to_string(),
            _ => String::new(),
        };
        let number = |key: &str| match raw.get(key) {
            Some(Value::Number(number)) => number
                .as_i64()
                .or_else(|| number.as_f64().map(|n| n as i64))
                .unwrap_or_default(),
            Some(Value::String(text)) => text.parse().unwrap_or_default(),
            _ => 0,
        };
        let listed = |key: &str| serde_json::from_str::<Value>(&text(key)).unwrap_or(Value::Null);
        let reactions = match listed("reactions") {
            Value::Object(map) => map
                .into_iter()
                .map(|(emoji, users)| {
                    let users = users
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|user| match user {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        })
                        .collect::<Vec<_>>();
                    (emoji, users)
                })
                .filter(|(_, users)| !users.is_empty())
                .collect(),
            _ => BTreeMap::new(),
        };
        let attachments = match listed("attachments") {
            Value::Array(items) => items,
            _ => Vec::new(),
        };
        Comment {
            id: text("id"),
            parent: text("parent_comment_id"),
            content: text("content"),
            author: text("author_id"),
            created_at: number("created_at"),
            updated_at: number("updated_at"),
            resolved: matches!(raw.get("is_resolved"), Some(Value::Bool(true))),
            reactions,
            attachments,
            raw,
        }
    }

    pub fn shown(&self) -> Value {
        let mut shown = self.raw.clone();
        if let Some(fields) = shown.as_object_mut() {
            fields.insert("attachments".into(), self.attachments.clone().into());
        }
        shown
    }

    pub fn is_reply(&self) -> bool {
        !self.parent.is_empty()
    }

    pub fn was_edited(&self) -> bool {
        self.updated_at > self.created_at
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    pub first: Comment,
    pub replies: Vec<Comment>,
}

fn row_map(root: &MapRef, txn: &impl ReadTxn) -> Option<MapRef> {
    match root.get(txn, ROW) {
        Some(Out::YMap(row)) => Some(row),
        _ => None,
    }
}

pub fn database_of_row(doc: &Doc) -> Option<String> {
    let root = doc.get_or_insert_map(ROOT);
    let txn = doc.transact();
    let row = row_map(&root, &txn)?;
    match row.get(&txn, "database_id") {
        Some(Out::Any(Any::String(id))) => Some(id.to_string()),
        _ => None,
    }
}

fn comments_map(root: &MapRef, txn: &impl ReadTxn) -> Result<Option<MapRef>> {
    match root.get(txn, COMMENTS) {
        Some(Out::YMap(map)) => Ok(Some(map)),
        None => Ok(None),
        Some(_) => Err(Error::Other(
            "The comments of this row are not stored as the web app stores them; appf leaves them alone."
                .into(),
        )),
    }
}

pub fn read(doc: &Doc) -> Result<Vec<Comment>> {
    let root = doc.get_or_insert_map(ROOT);
    let txn = doc.transact();
    let Some(map) = comments_map(&root, &txn)? else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for (key, out) in map.iter(&txn) {
        let Out::YMap(comment) = out else {
            continue;
        };
        let raw = serde_json::to_value(comment.to_json(&txn)).unwrap_or(Value::Null);
        let mut comment = Comment::from_raw(raw);
        if comment.id.is_empty() {
            comment.id = key.to_string();
        }
        found.push(comment);
    }
    Ok(found)
}

pub fn threads(comments: &[Comment], show: Show) -> Vec<Thread> {
    let mut firsts: Vec<&Comment> = comments
        .iter()
        .filter(|c| !c.is_reply())
        .filter(|c| match show {
            Show::Open => !c.resolved,
            Show::Resolved => c.resolved,
            Show::All => true,
        })
        .collect();
    firsts.sort_by_key(|c| c.created_at);
    firsts
        .into_iter()
        .map(|first| {
            let mut replies: Vec<Comment> = comments
                .iter()
                .filter(|c| c.parent == first.id)
                .cloned()
                .collect();
            replies.sort_by_key(|c| c.created_at);
            Thread {
                first: first.clone(),
                replies,
            }
        })
        .collect()
}

pub fn find<'a>(comments: &'a [Comment], id: &str) -> Result<&'a Comment> {
    comments.iter().find(|c| c.id == id).ok_or_else(|| {
        Error::Validation(format!(
            "There is no comment {id} on this row. Run `appf db row comment list <DB> <ROW_ID> --show all` to see the ids."
        ))
    })
}

fn mention(after: &str) -> Option<(&str, &str, &str)> {
    let (name, tail) = after.split_once("](")?;
    let (person, tail) = tail.split_once(')')?;
    let plain = !name.is_empty()
        && !name.contains(['\n', ']'])
        && !person.is_empty()
        && !person.contains(char::is_whitespace);
    plain.then_some((name, person, tail))
}

pub fn mentions_shown(content: &str) -> String {
    let mut out = String::new();
    let mut rest = content;
    while let Some(start) = rest.find("@[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match mention(after) {
            Some((name, _, tail)) => {
                out.push('@');
                out.push_str(name);
                rest = tail;
            }
            None => {
                out.push_str("@[");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn mentioned_people(content: &str) -> Vec<String> {
    let mut people: Vec<String> = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("@[") {
        rest = &rest[start + 2..];
        let Some((_, person, tail)) = mention(rest) else {
            continue;
        };
        rest = tail;
        if uuid::Uuid::parse_str(person).is_ok() && !people.iter().any(|p| p == person) {
            people.push(person.to_string());
        }
    }
    people
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonMention {
    pub start: usize,
    pub end: usize,
    pub who: String,
}

pub fn mentions_by_person(content: &str) -> Vec<PersonMention> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = content[from..].find("@[") {
        let start = from + at;
        from = start + 2;
        let rest = &content[from..];
        let Some(close) = rest.find(']') else {
            break;
        };
        if rest[..close].contains('\n') {
            continue;
        }
        let Some(target) = rest[close..].strip_prefix("](person:") else {
            continue;
        };
        let Some(length) = target.find([')', '\n']) else {
            continue;
        };
        if target.as_bytes()[length] != b')' {
            continue;
        }
        let end = from + close + "](person:".len() + length + 1;
        found.push(PersonMention {
            start,
            end,
            who: target[..length].trim().to_string(),
        });
        from = end;
    }
    found
}

pub fn mention_label(name: &str, email: &str) -> String {
    let shown = if name.trim().is_empty() { email } else { name };
    shown.replace([']', '\n'], " ")
}

pub fn with_mentions_written(content: &str, people: &[(PersonMention, String, String)]) -> String {
    let mut out = String::new();
    let mut from = 0;
    for (mention, label, id) in people {
        out.push_str(&content[from..mention.start]);
        out.push_str(&format!("@[{label}]({id})"));
        from = mention.end;
    }
    out.push_str(&content[from..]);
    out
}

pub struct NewComment<'a> {
    pub id: &'a str,
    pub parent: &'a str,
    pub content: &'a str,
    pub author: &'a str,
    pub now: i64,
    pub attachments: &'a [Value],
}

fn number(seconds: i64) -> In {
    In::from(Any::Number(Number::Int(seconds)))
}

fn text(value: &str) -> In {
    In::from(Any::String(value.into()))
}

pub fn add(doc: &Doc, new: &NewComment) -> Result<()> {
    let root = doc.get_or_insert_map(ROOT);
    let existing = {
        let txn = doc.transact();
        comments_map(&root, &txn)?
    };
    let mut txn = doc.transact_mut();
    let map = match existing {
        Some(map) => map,
        None => root.insert(
            &mut txn,
            COMMENTS,
            MapPrelim::from_iter(Vec::<(&str, In)>::new()),
        ),
    };
    let entries: Vec<(&str, In)> = vec![
        ("id", text(new.id)),
        ("parent_comment_id", text(new.parent)),
        ("content", text(new.content)),
        ("author_id", text(new.author)),
        ("created_at", number(new.now)),
        ("updated_at", number(new.now)),
        ("is_resolved", In::from(Any::Bool(false))),
        ("resolved_by", text("")),
        ("resolved_at", number(0)),
        ("reactions", text("{}")),
        (
            "attachments",
            text(&Value::from(new.attachments.to_vec()).to_string()),
        ),
    ];
    map.insert(&mut txn, new.id, MapPrelim::from_iter(entries));
    Ok(())
}

fn comment_map(doc: &Doc, id: &str) -> Result<MapRef> {
    let root = doc.get_or_insert_map(ROOT);
    let txn = doc.transact();
    let map = comments_map(&root, &txn)?;
    match map.and_then(|map| map.get(&txn, id)) {
        Some(Out::YMap(comment)) => Ok(comment),
        _ => Err(Error::Validation(format!(
            "There is no comment {id} on this row."
        ))),
    }
}

fn change(doc: &Doc, id: &str, entries: Vec<(&str, In)>) -> Result<()> {
    let comment = comment_map(doc, id)?;
    let mut txn = doc.transact_mut();
    for (key, value) in entries {
        comment.insert(&mut txn, key, value);
    }
    Ok(())
}

pub fn edit(doc: &Doc, id: &str, content: &str, now: i64) -> Result<()> {
    change(
        doc,
        id,
        vec![("content", text(content)), ("updated_at", number(now))],
    )
}

pub fn resolve(doc: &Doc, id: &str, resolved: bool, by: &str, now: i64) -> Result<()> {
    change(
        doc,
        id,
        vec![
            ("is_resolved", In::from(Any::Bool(resolved))),
            ("resolved_by", text(if resolved { by } else { "" })),
            ("resolved_at", number(if resolved { now } else { 0 })),
            ("updated_at", number(now)),
        ],
    )
}

pub fn reactions_with(
    reactions: &BTreeMap<String, Vec<String>>,
    emoji: &str,
    user: &str,
    present: bool,
) -> BTreeMap<String, Vec<String>> {
    let mut next = reactions.clone();
    let users = next.entry(emoji.to_string()).or_default();
    users.retain(|u| u != user);
    if present {
        users.push(user.to_string());
    }
    next.retain(|_, users| !users.is_empty());
    next
}

pub fn react(
    doc: &Doc,
    comment: &Comment,
    emoji: &str,
    user: &str,
    present: bool,
    now: i64,
) -> Result<()> {
    let reactions = reactions_with(&comment.reactions, emoji, user, present);
    let stored = json!(reactions).to_string();
    change(
        doc,
        &comment.id,
        vec![("reactions", text(&stored)), ("updated_at", number(now))],
    )
}

pub fn delete(doc: &Doc, comments: &[Comment], id: &str) -> Result<Vec<String>> {
    comment_map(doc, id)?;
    let mut gone: Vec<String> = comments
        .iter()
        .filter(|c| c.parent == id)
        .map(|c| c.id.clone())
        .collect();
    gone.push(id.to_string());
    let root = doc.get_or_insert_map(ROOT);
    let map = {
        let txn = doc.transact();
        comments_map(&root, &txn)?
    };
    if let Some(map) = map {
        let mut txn = doc.transact_mut();
        for key in &gone {
            map.remove(&mut txn, key);
        }
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "0f0e0d0c-0000-4000-8000-000000000001";
    const YOU: &str = "0f0e0d0c-0000-4000-8000-000000000002";

    fn row() -> Doc {
        let doc = Doc::new();
        let root = doc.get_or_insert_map(ROOT);
        let mut txn = doc.transact_mut();
        root.insert(
            &mut txn,
            ROW,
            MapPrelim::from_iter(vec![("database_id", text("db-1")), ("id", text("row-1"))]),
        );
        drop(txn);
        doc
    }

    fn put(doc: &Doc, id: &str, parent: &str, content: &str, now: i64) {
        add(
            doc,
            &NewComment {
                id,
                parent,
                content,
                author: ME,
                now,
                attachments: &[],
            },
        )
        .unwrap();
    }

    #[test]
    fn a_row_without_comments_has_none_and_is_left_unchanged() {
        let doc = row();
        assert!(read(&doc).unwrap().is_empty());
        let root = doc.get_or_insert_map(ROOT);
        let txn = doc.transact();
        assert!(root.get(&txn, COMMENTS).is_none());
    }

    #[test]
    fn a_new_comment_holds_every_key_the_web_app_writes() {
        let doc = row();
        put(&doc, "c1", "", "Which date?", 100);
        let found = read(&doc).unwrap();
        assert_eq!(found.len(), 1);
        let raw = &found[0].raw;
        assert_eq!(raw["id"], "c1");
        assert_eq!(raw["parent_comment_id"], "");
        assert_eq!(raw["content"], "Which date?");
        assert_eq!(raw["author_id"], ME);
        assert_eq!(raw["created_at"].as_f64(), Some(100.0));
        assert_eq!(raw["updated_at"].as_f64(), Some(100.0));
        assert_eq!(raw["is_resolved"], false);
        assert_eq!(raw["resolved_by"], "");
        assert_eq!(raw["resolved_at"].as_f64(), Some(0.0));
        assert_eq!(raw["reactions"], "{}");
        assert_eq!(raw["attachments"], "[]");
        assert_eq!(database_of_row(&doc).as_deref(), Some("db-1"));
    }

    #[test]
    fn threads_are_oldest_first_with_their_replies_under_them() {
        let doc = row();
        put(&doc, "late", "", "second", 300);
        put(&doc, "early", "", "first", 100);
        put(&doc, "r2", "early", "reply b", 250);
        put(&doc, "r1", "early", "reply a", 200);
        put(&doc, "lost", "gone", "orphan", 150);
        let all = threads(&read(&doc).unwrap(), Show::Open);
        let ids: Vec<_> = all.iter().map(|t| t.first.id.as_str()).collect();
        assert_eq!(ids, ["early", "late"]);
        let replies: Vec<_> = all[0].replies.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(replies, ["r1", "r2"]);
    }

    #[test]
    fn resolved_threads_show_only_when_asked() {
        let doc = row();
        put(&doc, "a", "", "open one", 100);
        put(&doc, "b", "", "done one", 200);
        resolve(&doc, "b", true, ME, 300).unwrap();
        let comments = read(&doc).unwrap();
        let ids = |show| {
            threads(&comments, show)
                .into_iter()
                .map(|t| t.first.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Show::Open), ["a"]);
        assert_eq!(ids(Show::Resolved), ["b"]);
        assert_eq!(ids(Show::All), ["a", "b"]);
        let b = find(&comments, "b").unwrap();
        assert_eq!(b.raw["resolved_by"], ME);
        assert_eq!(b.raw["resolved_at"].as_f64(), Some(300.0));
    }

    #[test]
    fn reopening_clears_who_resolved_it() {
        let doc = row();
        put(&doc, "a", "", "x", 100);
        resolve(&doc, "a", true, ME, 200).unwrap();
        resolve(&doc, "a", false, ME, 300).unwrap();
        let a = read(&doc).unwrap().remove(0);
        assert!(!a.resolved);
        assert_eq!(a.raw["resolved_by"], "");
        assert_eq!(a.raw["resolved_at"].as_f64(), Some(0.0));
        assert_eq!(a.updated_at, 300);
    }

    #[test]
    fn an_edit_changes_the_text_and_marks_it_edited() {
        let doc = row();
        put(&doc, "a", "", "old", 100);
        edit(&doc, "a", "new", 150).unwrap();
        let a = read(&doc).unwrap().remove(0);
        assert_eq!(a.content, "new");
        assert!(a.was_edited());
        assert!(edit(&doc, "nope", "x", 1).is_err());
    }

    #[test]
    fn a_reaction_is_added_once_and_removed_again() {
        let doc = row();
        put(&doc, "a", "", "x", 100);
        let a = read(&doc).unwrap().remove(0);
        react(&doc, &a, "👍", ME, true, 110).unwrap();
        let a = read(&doc).unwrap().remove(0);
        react(&doc, &a, "👍", ME, true, 120).unwrap();
        let a = read(&doc).unwrap().remove(0);
        assert_eq!(a.reactions["👍"], [ME]);
        let stored: Value = serde_json::from_str(a.raw["reactions"].as_str().unwrap()).unwrap();
        assert_eq!(stored, json!({"👍": [ME]}));
        react(&doc, &a, "👍", ME, false, 130).unwrap();
        let a = read(&doc).unwrap().remove(0);
        assert!(a.reactions.is_empty());
        assert_eq!(a.raw["reactions"], "{}");
    }

    #[test]
    fn removing_a_reaction_keeps_the_ones_of_others() {
        let mut given = BTreeMap::new();
        given.insert("🎉".to_string(), vec![YOU.to_string(), ME.to_string()]);
        let next = reactions_with(&given, "🎉", ME, false);
        assert_eq!(next["🎉"], [YOU]);
    }

    #[test]
    fn deleting_a_first_comment_deletes_its_replies() {
        let doc = row();
        put(&doc, "a", "", "x", 100);
        put(&doc, "r", "a", "y", 110);
        put(&doc, "b", "", "z", 120);
        let comments = read(&doc).unwrap();
        let gone = delete(&doc, &comments, "a").unwrap();
        assert_eq!(gone, ["r", "a"]);
        let left: Vec<_> = read(&doc).unwrap().into_iter().map(|c| c.id).collect();
        assert_eq!(left, ["b"]);
    }

    #[test]
    fn deleting_a_reply_leaves_its_thread() {
        let doc = row();
        put(&doc, "a", "", "x", 100);
        put(&doc, "r", "a", "y", 110);
        let comments = read(&doc).unwrap();
        delete(&doc, &comments, "r").unwrap();
        let left: Vec<_> = read(&doc).unwrap().into_iter().map(|c| c.id).collect();
        assert_eq!(left, ["a"]);
    }

    #[test]
    fn comments_written_by_other_apps_are_read_with_numbers_as_text() {
        let raw = json!({
            "id": "x", "parent_comment_id": "", "content": "hi", "author_id": 42,
            "created_at": "100", "updated_at": 100, "is_resolved": true,
            "reactions": "not json", "attachments": "[{\"name\":\"a.png\"}]"
        });
        let c = Comment::from_raw(raw);
        assert_eq!(c.author, "42");
        assert_eq!(c.created_at, 100);
        assert!(c.resolved);
        assert!(!c.was_edited());
        assert!(c.reactions.is_empty());
        assert_eq!(c.attachments[0]["name"], "a.png");
    }

    #[test]
    fn a_comment_keeps_its_files_as_the_web_app_stores_them() {
        let doc = row();
        let file = json!({"id": "f1", "name": "plan.pdf", "url": "http://x/f", "file_type": "application/pdf", "size": 3, "uploaded_at": 1000});
        add(
            &doc,
            &NewComment {
                id: "c1",
                parent: "",
                content: "",
                author: ME,
                now: 1,
                attachments: std::slice::from_ref(&file),
            },
        )
        .unwrap();
        let c = read(&doc).unwrap().remove(0);
        assert_eq!(c.attachments, [file]);
        assert!(c.raw["attachments"].is_string());
        assert_eq!(c.shown()["attachments"], json!(c.attachments));
        assert_eq!(c.shown()["content"], c.raw["content"]);
    }

    #[test]
    fn a_mention_by_person_is_found_with_its_place() {
        let text = "Hi @[Ada](person:Ada Lovelace), @[x](person:b@example.com) and @[Bo](0f0e) a@[b](person:c";
        let found = mentions_by_person(text);
        let who: Vec<_> = found.iter().map(|m| m.who.as_str()).collect();
        assert_eq!(who, ["Ada Lovelace", "b@example.com"]);
        assert_eq!(
            &text[found[0].start..found[0].end],
            "@[Ada](person:Ada Lovelace)"
        );
        assert!(mentions_by_person("@[a\nb](person:x)").is_empty());
        assert!(mentions_by_person("@[a](person:x\ny)").is_empty());
    }

    #[test]
    fn a_mention_is_written_with_the_id_as_the_picker_writes_it() {
        let text = "Ask @[Ada](person:ada@example.com) and @[me](person:Bo) now";
        let found = mentions_by_person(text);
        let people: Vec<_> = found
            .into_iter()
            .zip([("Ada L", YOU), ("Bo", ME)])
            .map(|(m, (name, id))| (m, name.to_string(), id.to_string()))
            .collect();
        assert_eq!(
            with_mentions_written(text, &people),
            format!("Ask @[Ada L]({YOU}) and @[Bo]({ME}) now")
        );
    }

    #[test]
    fn the_label_is_the_name_or_else_the_email_without_brackets() {
        assert_eq!(mention_label("Ada", "a@example.com"), "Ada");
        assert_eq!(mention_label(" ", "a@example.com"), "a@example.com");
        assert_eq!(mention_label("A]b\nc", ""), "A b c");
    }

    #[test]
    fn mentions_show_as_at_and_the_name() {
        let person = "0f0e0d0c-0000-4000-8000-000000000003";
        let text = format!("Ask @[Ann Lee]({person}) and @[Bo]({person}) or mail a@[b]");
        assert_eq!(mentions_shown(&text), "Ask @Ann Lee and @Bo or mail a@[b]");
        assert_eq!(mentioned_people(&text), [person]);
        assert!(mentioned_people("@[x](not-an-id)").is_empty());
    }
}
