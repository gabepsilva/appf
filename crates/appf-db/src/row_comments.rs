use std::collections::HashMap;
use std::path::{Path, PathBuf};

use appf_core::collab_edit::{
    fetch_collab_doc, now_unix, push_web_update, COLLAB_TYPE_DATABASE_ROW,
};
use appf_core::local_file::read_regular_file;
use appf_core::mention_lookup::{find_person, people_of};
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use appf_formula::{Clock, Moment};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use yrs::{Doc, ReadTxn, StateVector, Transact};

use crate::cmds::resolve_database;
use crate::comments::{self, Comment, NewComment, Show, Thread};
use crate::row_actions::need_a_row_id;

const TIME_PATTERN: &str = "YYYY-MM-DD HH:mm";

#[derive(Debug, Args)]
pub struct RowArgs {
    #[arg(help = "Database id, or PATH / view id of a database view, such as a grid or a list")]
    pub db: String,
    #[arg(help = "Row id")]
    pub row_id: String,
}

#[derive(Debug, Subcommand)]
pub enum CommentCmd {
    #[command(
        about = "List the comments of a row, as the row page of the web app shows them",
        visible_alias = "ls"
    )]
    List {
        #[command(flatten)]
        row: RowArgs,
        #[arg(
            long,
            value_enum,
            default_value_t = Show::Open,
            help = "Which threads: the row page shows the open ones, the Feed view all of them"
        )]
        show: Show,
    },
    #[command(about = "Add a comment to a row, as \"Add a comment...\" of the row page does")]
    Add {
        #[command(flatten)]
        row: RowArgs,
        #[arg(
            value_name = "TEXT",
            allow_hyphen_values = true,
            required_unless_present = "files",
            help = "The text of the comment. @[Name](person:NAME) mentions a member, by name, email or id"
        )]
        content: Option<String>,
        #[arg(
            long = "file",
            value_name = "FILE",
            help = "Attach a local file; give it again for more files"
        )]
        files: Vec<PathBuf>,
    },
    #[command(about = "Reply to a comment; the reply goes at the end of its thread")]
    Reply {
        #[command(flatten)]
        row: RowArgs,
        #[arg(
            value_name = "COMMENT_ID",
            help = "The comment to answer, as `appf db row comment list` shows it"
        )]
        comment_id: String,
        #[arg(
            value_name = "TEXT",
            allow_hyphen_values = true,
            required_unless_present = "files",
            help = "The text of the reply. @[Name](person:NAME) mentions a member"
        )]
        content: Option<String>,
        #[arg(
            long = "file",
            value_name = "FILE",
            help = "Attach a local file; give it again for more files"
        )]
        files: Vec<PathBuf>,
    },
    #[command(about = "Resolve a thread, or open it again with --reopen")]
    Resolve {
        #[command(flatten)]
        row: RowArgs,
        #[arg(
            value_name = "COMMENT_ID",
            help = "The first comment of the thread, as `appf db row comment list` shows it"
        )]
        comment_id: String,
        #[arg(long, help = "Open the thread again (the web app's Reopen)")]
        reopen: bool,
    },
    #[command(about = "Change the text of one of your comments (the web app's Edit)")]
    Edit {
        #[command(flatten)]
        row: RowArgs,
        #[arg(value_name = "COMMENT_ID", help = "The comment to change")]
        comment_id: String,
        #[arg(
            value_name = "TEXT",
            allow_hyphen_values = true,
            help = "The new text. @[Name](person:NAME) mentions a member"
        )]
        content: String,
    },
    #[command(about = "Show the files of a comment with their links, or save one with -o")]
    File {
        #[command(flatten)]
        row: RowArgs,
        #[arg(value_name = "COMMENT_ID", help = "The comment that holds the file")]
        comment_id: String,
        #[arg(
            value_name = "NAME",
            help = "The file, by its name or id; needed with -o when the comment has more than one"
        )]
        name: Option<String>,
        #[arg(short, long, value_name = "LOCAL_FILE", help = "Save the file here")]
        output: Option<PathBuf>,
        #[arg(long, help = "Overwrite the local file when it exists")]
        force: bool,
    },
    #[command(about = "Add a reaction (an emoji) to a comment, or take yours off with --remove")]
    React {
        #[command(flatten)]
        row: RowArgs,
        #[arg(value_name = "COMMENT_ID", help = "The comment to react to")]
        comment_id: String,
        #[arg(value_name = "EMOJI", help = "The emoji, for example 👍")]
        emoji: String,
        #[arg(long, help = "Take your reaction off")]
        remove: bool,
    },
    #[command(
        about = "Delete one of your comments; deleting the first comment of a thread deletes its replies too",
        visible_alias = "rm"
    )]
    Delete {
        #[command(flatten)]
        row: RowArgs,
        #[arg(value_name = "COMMENT_ID", help = "The comment to delete")]
        comment_id: String,
        #[arg(
            long,
            help = "Really delete; without it the command only says what it would delete"
        )]
        yes: bool,
    },
}

struct OpenRow<'a> {
    ctx: &'a Ctx,
    ws: String,
    db: String,
    id: String,
    doc: Doc,
    since: StateVector,
    comments: Vec<Comment>,
}

impl<'a> OpenRow<'a> {
    async fn open(ctx: &'a Ctx, row: &RowArgs) -> Result<OpenRow<'a>> {
        need_a_row_id(&row.db, &row.row_id)?;
        let ws = ctx.workspace_id().await?;
        let db = resolve_database(ctx, &ws, &row.db).await?;
        let missing = |why: String| {
            Error::Other(format!(
                "Row {} was not found in database {db}{why}",
                row.row_id
            ))
        };
        let doc = fetch_collab_doc(&ctx.client, &ws, &row.row_id, COLLAB_TYPE_DATABASE_ROW)
            .await
            .map_err(|e| missing(format!(": {e}")))?;
        match comments::database_of_row(&doc) {
            Some(owner) if owner == db => {}
            Some(owner) => {
                return Err(Error::Validation(format!(
                    "Row {} belongs to database {owner}, not to {db}.",
                    row.row_id
                )))
            }
            None => return Err(missing(".".into())),
        }
        let since = doc.transact().state_vector();
        let comments = comments::read(&doc)?;
        Ok(OpenRow {
            ctx,
            ws,
            db,
            id: row.row_id.clone(),
            doc,
            since,
            comments,
        })
    }

    async fn save(&self) -> Result<usize> {
        push_web_update(
            &self.ctx.client,
            &self.ws,
            &self.id,
            COLLAB_TYPE_DATABASE_ROW,
            &self.doc,
            &self.since,
        )
        .await
    }

    fn find(&self, id: &str) -> Result<&Comment> {
        comments::find(&self.comments, id)
    }

    fn first_of<'c>(&'c self, comment: &'c Comment) -> Result<&'c Comment> {
        if comment.is_reply() {
            self.find(&comment.parent)
        } else {
            Ok(comment)
        }
    }

    async fn notify(
        &self,
        author: &str,
        comment_id: &str,
        content: &str,
        reply_to: Option<&str>,
        earlier: &str,
    ) {
        let before = comments::mentioned_people(earlier);
        let mentioned: Vec<String> = comments::mentioned_people(content)
            .into_iter()
            .filter(|p| !before.contains(p))
            .collect();
        let participants: Vec<String> = match reply_to {
            Some(first) => {
                let mut people: Vec<String> = Vec::new();
                for c in &self.comments {
                    let in_thread = c.id == first || c.parent == first;
                    let person = uuid::Uuid::parse_str(&c.author).is_ok() && c.author != author;
                    if in_thread && person && !people.contains(&c.author) {
                        people.push(c.author.clone());
                    }
                }
                people
            }
            None => Vec::new(),
        };
        if mentioned.is_empty() && participants.is_empty() {
            return;
        }
        if let Err(e) = self
            .send_notification(comment_id, content, reply_to, &mentioned, &participants)
            .await
        {
            eprintln!("warning: the comment is saved, but the people in it were not told: {e}");
        }
    }

    async fn send_notification(
        &self,
        comment_id: &str,
        content: &str,
        reply_to: Option<&str>,
        mentioned: &[String],
        participants: &[String],
    ) -> Result<()> {
        let view = self.a_view().await?;
        let path = format!(
            "/api/workspace/{}/database/{view}/row/{}/comment/notification",
            self.ws, self.id
        );
        let short: String = content.chars().take(2000).collect();
        let mut body = json!({
            "comment_id": comment_id,
            "content": short,
            "mentioned_user_uuids": mentioned,
            "reply_participant_uuids": participants,
        });
        if let (Some(first), Some(map)) = (reply_to, body.as_object_mut()) {
            map.insert("parent_comment_id".into(), json!(first));
        }
        self.ctx.send(Method::POST, &path, Some(body)).await?;
        Ok(())
    }

    async fn a_view(&self) -> Result<String> {
        let list = self
            .ctx
            .get(&format!("/api/workspace/{}/database", self.ws), &[])
            .await?;
        let databases = list.as_array().cloned().unwrap_or_default();
        databases
            .iter()
            .find(|d| str_field(d, "id", "") == self.db)
            .and_then(|d| d.get("views")?.as_array()?.first().cloned())
            .map(|v| str_field(&v, "view_id", "").to_string())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| Error::Other(format!("database {} has no view", self.db)))
    }
}

struct Me {
    uuid: String,
    uid: String,
}

impl Me {
    async fn load(ctx: &Ctx) -> Result<Me> {
        let profile = ctx.get("/api/user/profile", &[]).await?;
        let text = |key: &str| match profile.get(key) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(number)) => number.to_string(),
            _ => String::new(),
        };
        let me = Me {
            uuid: text("uuid"),
            uid: text("uid"),
        };
        if me.uuid.is_empty() {
            return Err(Error::Other(
                "The server did not say who you are (no uuid in the profile).".into(),
            ));
        }
        Ok(me)
    }

    fn wrote(&self, comment: &Comment) -> bool {
        comment.author == self.uuid || (!self.uid.is_empty() && comment.author == self.uid)
    }
}

fn checked(content: &str, files: usize) -> Result<&str> {
    if content.trim().is_empty() && files == 0 {
        return Err(Error::Validation(
            "The text is empty. The web app takes no empty comment; attach a file with --file or write a text.".into(),
        ));
    }
    Ok(content)
}

async fn with_people(ctx: &Ctx, ws: &str, content: &str) -> Result<String> {
    let found = comments::mentions_by_person(content);
    if found.is_empty() {
        return Ok(content.to_string());
    }
    let answer = ctx
        .get(&format!("/api/workspace/{ws}/mentionable-person"), &[])
        .await?;
    let people = people_of(&answer);
    let mut written = Vec::new();
    for mention in found {
        let person = find_person(&people, &mention.who)?;
        let label = comments::mention_label(&person.name, &person.email);
        written.push((mention, label, person.id.clone()));
    }
    Ok(comments::with_mentions_written(content, &written))
}

struct LocalFile {
    name: String,
    file_type: String,
    bytes: Vec<u8>,
}

fn read_files(paths: &[PathBuf]) -> Result<Vec<LocalFile>> {
    paths
        .iter()
        .map(|path| {
            let bytes = read_regular_file(path).map_err(|refused| {
                Error::Validation(format!(
                    "Cannot read the local file '{}': {refused}. Check the path.",
                    path.display()
                ))
            })?;
            Ok(LocalFile {
                name: file_name(path),
                file_type: file_type(path),
                bytes,
            })
        })
        .collect()
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string())
}

fn file_type(path: &Path) -> String {
    mime_guess::from_path(path)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string()
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn attachment(file: &LocalFile, url: &str, now: i64) -> Value {
    json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "name": file.name,
        "url": url,
        "file_type": file.file_type,
        "size": file.bytes.len(),
        "uploaded_at": now,
    })
}

async fn upload(ctx: &Ctx, ws: &str, view: &str, files: &[LocalFile]) -> Result<Vec<Value>> {
    let mut attached = Vec::new();
    for file in files {
        let answer = ctx
            .client
            .upload_file_multipart(ws, view, &file.bytes, &file.file_type)
            .await?;
        let url = str_field(&answer, "url", "");
        if url.is_empty() {
            return Err(Error::Other(format!(
                "The server took {} but gave no link to it.",
                file.name
            )));
        }
        attached.push(attachment(file, url, now_millis()));
    }
    Ok(attached)
}

fn notified_text(content: &str, attachments: &[Value]) -> String {
    if !content.trim().is_empty() {
        return content.to_string();
    }
    attachments
        .iter()
        .map(|file| str_field(file, "name", "").to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn pick_files<'c>(comment: &'c Comment, wanted: Option<&str>) -> Result<Vec<&'c Value>> {
    if comment.attachments.is_empty() {
        return Err(Error::Validation(format!(
            "Comment {} has no file.",
            comment.id
        )));
    }
    let Some(wanted) = wanted else {
        return Ok(comment.attachments.iter().collect());
    };
    if let Some(file) = comment
        .attachments
        .iter()
        .find(|file| str_field(file, "id", "") == wanted)
    {
        return Ok(vec![file]);
    }
    let named: Vec<&Value> = comment
        .attachments
        .iter()
        .filter(|file| str_field(file, "name", "") == wanted)
        .collect();
    match named.len() {
        0 => Err(Error::Validation(format!(
            "Comment {} has no file '{wanted}'. Run the command without a name to see its files.",
            comment.id
        ))),
        1 => Ok(named),
        _ => Err(Error::Validation(format!(
            "Comment {} has more than one file named '{wanted}'. Give the id instead.",
            comment.id
        ))),
    }
}

fn only_your_own(me: &Me, comment: &Comment, what: &str) -> Result<()> {
    if me.wrote(comment) {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "Comment {} was written by someone else. The web app lets only its author {what} it.",
        comment.id
    )))
}

async fn names(ctx: &Ctx, ws: &str) -> HashMap<String, String> {
    let Ok(answer) = ctx
        .get(&format!("/api/workspace/{ws}/mentionable-person"), &[])
        .await
    else {
        return HashMap::new();
    };
    let mut names = HashMap::new();
    for person in answer
        .get("persons")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = str_field(person, "name", "").to_string();
        for key in ["person_id", "uid"] {
            match person.get(key) {
                Some(Value::String(id)) => {
                    names.insert(id.clone(), name.clone());
                }
                Some(Value::Number(id)) => {
                    names.insert(id.to_string(), name.clone());
                }
                _ => {}
            }
        }
    }
    names
}

fn in_order(threads: &[Thread]) -> Vec<&Comment> {
    threads
        .iter()
        .flat_map(|t| std::iter::once(&t.first).chain(t.replies.iter()))
        .collect()
}

fn shown_text(comment: &Comment) -> String {
    let mut text = comments::mentions_shown(&comment.content);
    for file in &comment.attachments {
        let name = str_field(file, "name", "file");
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&format!("[file: {name}]"));
    }
    term_safe_line(&text)
}

fn shown_reactions(comment: &Comment) -> String {
    comment
        .reactions
        .iter()
        .map(|(emoji, users)| format!("{} {}", term_safe_line(emoji), users.len()))
        .collect::<Vec<_>>()
        .join("  ")
}

fn table_rows(
    threads: &[Thread],
    names: &HashMap<String, String>,
    clock: &Clock,
) -> Vec<Vec<String>> {
    in_order(threads)
        .into_iter()
        .map(|c| {
            let status = if c.is_reply() {
                "reply"
            } else if c.resolved {
                "resolved"
            } else {
                "open"
            };
            let by = names
                .get(&c.author)
                .filter(|name| !name.is_empty())
                .cloned()
                .unwrap_or_else(|| c.author.clone());
            let mut when = clock.write(Moment::from_seconds(c.created_at), TIME_PATTERN);
            if c.was_edited() {
                when.push_str(" (edited)");
            }
            vec![
                c.id.clone(),
                status.to_string(),
                term_safe_line(&by),
                when,
                shown_text(c),
                shown_reactions(c),
            ]
        })
        .collect()
}

async fn list(ctx: &Ctx, row: &RowArgs, show: Show) -> Result<()> {
    let open = OpenRow::open(ctx, row).await?;
    let threads = comments::threads(&open.comments, show);
    if ctx.json {
        let raw: Vec<Value> = in_order(&threads).into_iter().map(Comment::shown).collect();
        print_json(&json!({"database_id": open.db, "row_id": open.id, "comments": raw}));
        return Ok(());
    }
    if threads.is_empty() {
        println!("(no comments)");
        return Ok(());
    }
    let names = names(ctx, &open.ws).await;
    print_table(
        &["COMMENT ID", "STATUS", "BY", "WHEN", "TEXT", "REACTIONS"],
        &table_rows(&threads, &names, &Clock::here()),
    );
    Ok(())
}

async fn add(
    ctx: &Ctx,
    row: &RowArgs,
    content: &str,
    files: &[PathBuf],
    reply_to: Option<&str>,
) -> Result<Value> {
    let content = checked(content, files.len())?;
    let local = read_files(files)?;
    let (open, me) = tokio::try_join!(OpenRow::open(ctx, row), Me::load(ctx))?;
    let content = with_people(ctx, &open.ws, content).await?;
    let parent = match reply_to {
        Some(id) => {
            let first = open.first_of(open.find(id)?)?;
            if first.resolved {
                return Err(Error::Validation(format!(
                    "The thread of {id} is resolved, and the web app takes no reply to it. \
                     Open it again with `appf db row comment resolve {} {} {} --reopen`.",
                    row.db, row.row_id, first.id
                )));
            }
            first.id.clone()
        }
        None => String::new(),
    };
    let attachments = match local.is_empty() {
        true => Vec::new(),
        false => upload(ctx, &open.ws, &open.a_view().await?, &local).await?,
    };
    let id = uuid::Uuid::new_v4().to_string();
    comments::add(
        &open.doc,
        &NewComment {
            id: &id,
            parent: &parent,
            content: &content,
            author: &me.uuid,
            now: now_unix(),
            attachments: &attachments,
        },
    )?;
    open.save().await?;
    let first = (!parent.is_empty()).then_some(parent.as_str());
    let told = notified_text(&content, &attachments);
    open.notify(&me.uuid, &id, &told, first, "").await;
    let mut out = json!({"row_id": open.id, "comment_id": id});
    if let Some(first) = first {
        out["reply_to"] = json!(first);
    }
    if !attachments.is_empty() {
        out["attachments"] = json!(attachments);
    }
    Ok(out)
}

async fn files(
    ctx: &Ctx,
    row: &RowArgs,
    id: &str,
    wanted: Option<&str>,
    output: Option<&Path>,
    force: bool,
) -> Result<()> {
    let open = OpenRow::open(ctx, row).await?;
    let picked = pick_files(open.find(id)?, wanted)?;
    let Some(output) = output else {
        if ctx.json {
            print_json(&json!({"row_id": open.id, "comment_id": id, "files": picked}));
            return Ok(());
        }
        let rows: Vec<Vec<String>> = picked
            .iter()
            .map(|file| {
                [
                    str_field(file, "id", ""),
                    str_field(file, "name", ""),
                    str_field(file, "file_type", ""),
                    &file.get("size").map(Value::to_string).unwrap_or_default(),
                    str_field(file, "url", ""),
                ]
                .map(term_safe_line)
                .to_vec()
            })
            .collect();
        print_table(&["FILE ID", "NAME", "TYPE", "BYTES", "LINK"], &rows);
        return Ok(());
    };
    let [file] = picked.as_slice() else {
        return Err(Error::Validation(format!(
            "Comment {id} has {} files. Name the one to save.",
            picked.len()
        )));
    };
    let url = str_field(file, "url", "");
    if appf_file::parse_file_url(url).is_none() {
        return Err(Error::Validation(format!(
            "The link of '{}' does not point at the file storage of AppFlowy, so appf does not fetch it: {}",
            str_field(file, "name", ""),
            term_safe_line(url)
        )));
    }
    appf_file::download(ctx, url, None, output, force).await
}

async fn resolve(ctx: &Ctx, row: &RowArgs, id: &str, resolved: bool) -> Result<Value> {
    let (open, me) = tokio::try_join!(OpenRow::open(ctx, row), Me::load(ctx))?;
    let comment = open.find(id)?;
    if comment.is_reply() {
        return Err(Error::Validation(format!(
            "{id} is a reply. A whole thread is resolved: give its first comment, {}.",
            comment.parent
        )));
    }
    let changed = comment.resolved != resolved;
    if changed {
        comments::resolve(&open.doc, id, resolved, &me.uuid, now_unix())?;
        open.save().await?;
    }
    Ok(json!({"row_id": open.id, "comment_id": id, "is_resolved": resolved, "changed": changed}))
}

async fn edit(ctx: &Ctx, row: &RowArgs, id: &str, content: &str) -> Result<Value> {
    let content = checked(content, 0)?;
    let (open, me) = tokio::try_join!(OpenRow::open(ctx, row), Me::load(ctx))?;
    let comment = open.find(id)?;
    only_your_own(&me, comment, "edit")?;
    let content = with_people(ctx, &open.ws, content).await?;
    let earlier = comment.content.clone();
    comments::edit(&open.doc, id, &content, now_unix())?;
    open.save().await?;
    open.notify(&me.uuid, id, &content, None, &earlier).await;
    Ok(json!({"row_id": open.id, "comment_id": id, "edited": true}))
}

async fn react(ctx: &Ctx, row: &RowArgs, id: &str, emoji: &str, present: bool) -> Result<Value> {
    if emoji.is_empty() || emoji.chars().any(char::is_whitespace) {
        return Err(Error::Validation("Give one emoji, for example 👍.".into()));
    }
    let (open, me) = tokio::try_join!(OpenRow::open(ctx, row), Me::load(ctx))?;
    let comment = open.find(id)?;
    let had = comment
        .reactions
        .get(emoji)
        .is_some_and(|users| users.contains(&me.uuid));
    let changed = had != present;
    if changed {
        comments::react(&open.doc, comment, emoji, &me.uuid, present, now_unix())?;
        open.save().await?;
    }
    Ok(json!({
        "row_id": open.id, "comment_id": id, "emoji": emoji, "reacted": present, "changed": changed,
    }))
}

async fn delete(ctx: &Ctx, row: &RowArgs, id: &str, yes: bool) -> Result<Value> {
    let (open, me) = tokio::try_join!(OpenRow::open(ctx, row), Me::load(ctx))?;
    let comment = open.find(id)?;
    only_your_own(&me, comment, "delete")?;
    let replies: Vec<&Comment> = open.comments.iter().filter(|c| c.parent == id).collect();
    if !yes {
        let mut thread = vec![comment];
        thread.extend(replies.iter().copied());
        if ctx.json {
            let raw: Vec<Value> = thread.iter().map(|c| c.shown()).collect();
            print_json(&json!({"row_id": open.id, "would_delete": raw}));
        } else {
            println!(
                "Would delete {} comment(s) of row {}:",
                thread.len(),
                open.id
            );
            let rows: Vec<Vec<String>> = thread
                .iter()
                .map(|c| vec![c.id.clone(), shown_text(c)])
                .collect();
            print_table(&["COMMENT ID", "TEXT"], &rows);
        }
        return Err(Error::Validation(
            "Nothing was deleted. Run it again with --yes to delete it.".into(),
        ));
    }
    let gone = comments::delete(&open.doc, &open.comments, id)?;
    open.save().await?;
    Ok(json!({"row_id": open.id, "comment_id": id, "deleted": gone}))
}

pub async fn run(ctx: &Ctx, cmd: CommentCmd) -> Result<()> {
    let out = match cmd {
        CommentCmd::List { row, show } => return list(ctx, &row, show).await,
        CommentCmd::Add {
            row,
            content,
            files,
        } => add(ctx, &row, &content.unwrap_or_default(), &files, None).await?,
        CommentCmd::Reply {
            row,
            comment_id,
            content,
            files,
        } => {
            let content = content.unwrap_or_default();
            add(ctx, &row, &content, &files, Some(&comment_id)).await?
        }
        CommentCmd::File {
            row,
            comment_id,
            name,
            output,
            force,
        } => {
            let output = output.as_deref();
            return files(ctx, &row, &comment_id, name.as_deref(), output, force).await;
        }
        CommentCmd::Resolve {
            row,
            comment_id,
            reopen,
        } => resolve(ctx, &row, &comment_id, !reopen).await?,
        CommentCmd::Edit {
            row,
            comment_id,
            content,
        } => edit(ctx, &row, &comment_id, &content).await?,
        CommentCmd::React {
            row,
            comment_id,
            emoji,
            remove,
        } => react(ctx, &row, &comment_id, &emoji, !remove).await?,
        CommentCmd::Delete {
            row,
            comment_id,
            yes,
        } => delete(ctx, &row, &comment_id, yes).await?,
    };
    if ctx.json {
        print_json(&out);
    } else {
        println!("{}", term_safe_line(&summary(&out)));
    }
    Ok(())
}

fn summary(out: &Value) -> String {
    let id = str_field(out, "comment_id", "");
    let row = str_field(out, "row_id", "");
    let changed = out.get("changed").and_then(Value::as_bool);
    if let Some(to) = out.get("reply_to").and_then(Value::as_str) {
        return format!("Added reply {id} to {to}.");
    }
    if let Some(resolved) = out.get("is_resolved").and_then(Value::as_bool) {
        return match (resolved, changed) {
            (true, Some(false)) => format!("{id} is resolved already. Nothing was sent."),
            (false, Some(false)) => format!("{id} is open already. Nothing was sent."),
            (true, _) => format!("Resolved {id}."),
            (false, _) => format!("Opened {id} again."),
        };
    }
    if let Some(emoji) = out.get("emoji").and_then(Value::as_str) {
        let reacted = out.get("reacted").and_then(Value::as_bool) == Some(true);
        return match (reacted, changed) {
            (true, Some(false)) => {
                format!("You reacted {emoji} to {id} already. Nothing was sent.")
            }
            (false, Some(false)) => format!("You had no {emoji} on {id}. Nothing was sent."),
            (true, _) => format!("Added {emoji} to {id}."),
            (false, _) => format!("Took {emoji} off {id}."),
        };
    }
    if out.get("edited").is_some() {
        return format!("Changed comment {id}.");
    }
    if let Some(gone) = out.get("deleted").and_then(Value::as_array) {
        let replies = gone.len().saturating_sub(1);
        return if replies == 0 {
            format!("Deleted comment {id}.")
        } else {
            format!("Deleted comment {id} and its {replies} reply(ies).")
        };
    }
    format!("Added comment {id} to row {row}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(raw: Value) -> Comment {
        comments_from(vec![raw]).remove(0)
    }

    fn comments_from(raws: Vec<Value>) -> Vec<Comment> {
        let doc = Doc::new();
        for raw in &raws {
            comments::add(
                &doc,
                &NewComment {
                    id: str_field(raw, "id", ""),
                    parent: str_field(raw, "parent_comment_id", ""),
                    content: str_field(raw, "content", ""),
                    author: str_field(raw, "author_id", ""),
                    now: raw["created_at"].as_i64().unwrap_or_default(),
                    attachments: &[],
                },
            )
            .unwrap();
        }
        comments::read(&doc).unwrap()
    }

    #[test]
    fn the_table_shows_status_author_time_and_text() {
        let person = "0f0e0d0c-0000-4000-8000-000000000001";
        let all = comments_from(vec![
            json!({"id": "a", "content": format!("Ask @[Ann]({person})"), "author_id": person, "created_at": 0}),
            json!({"id": "b", "parent_comment_id": "a", "content": "ok", "author_id": "7", "created_at": 60}),
        ]);
        let threads = comments::threads(&all, Show::Open);
        let names = HashMap::from([(person.to_string(), "Ann".to_string())]);
        let clock = Clock::at(Moment(0), "UTC").unwrap();
        let rows = table_rows(&threads, &names, &clock);
        assert_eq!(
            rows,
            [
                ["a", "open", "Ann", "1970-01-01 00:00", "Ask @Ann", ""],
                ["b", "reply", "7", "1970-01-01 00:01", "ok", ""],
            ]
        );
    }

    #[test]
    fn a_file_shows_by_its_name() {
        let c = Comment {
            attachments: vec![json!({"name": "plan.pdf"})],
            ..comment(json!({"id": "a", "content": "see", "author_id": "x", "created_at": 1}))
        };
        assert_eq!(shown_text(&c), "see [file: plan.pdf]");
    }

    fn with_files(names: &[(&str, &str)]) -> Comment {
        Comment {
            attachments: names
                .iter()
                .map(|(id, name)| json!({"id": id, "name": name, "url": format!("http://x/{id}")}))
                .collect(),
            ..comment(json!({"id": "a", "content": "", "author_id": "x", "created_at": 1}))
        }
    }

    #[test]
    fn a_file_is_picked_by_its_id_or_its_name() {
        let c = with_files(&[("f1", "a.txt"), ("f2", "b.txt"), ("f3", "b.txt")]);
        assert_eq!(pick_files(&c, None).unwrap().len(), 3);
        assert_eq!(pick_files(&c, Some("a.txt")).unwrap()[0]["id"], "f1");
        assert_eq!(pick_files(&c, Some("f3")).unwrap()[0]["id"], "f3");
        assert!(pick_files(&c, Some("b.txt")).is_err());
        assert!(pick_files(&c, Some("c.txt")).is_err());
        assert!(pick_files(&with_files(&[]), None).is_err());
    }

    #[test]
    fn an_attachment_holds_what_the_web_app_stores() {
        let file = LocalFile {
            name: "plan.pdf".into(),
            file_type: file_type(Path::new("dir/plan.pdf")),
            bytes: vec![1, 2, 3],
        };
        let stored = attachment(&file, "http://x/f", 1_700_000_000_123);
        assert_eq!(stored["name"], "plan.pdf");
        assert_eq!(stored["url"], "http://x/f");
        assert_eq!(stored["file_type"], "application/pdf");
        assert_eq!(stored["size"], 3);
        assert_eq!(stored["uploaded_at"], 1_700_000_000_123_i64);
        assert!(uuid::Uuid::parse_str(stored["id"].as_str().unwrap()).is_ok());
        assert_eq!(file_type(Path::new("notes")), "application/octet-stream");
        assert_eq!(file_name(Path::new("/some/dir/notes.txt")), "notes.txt");
    }

    #[test]
    fn a_comment_of_only_files_is_told_by_their_names() {
        let files = [json!({"name": "a.png"}), json!({"name": "b.pdf"})];
        assert_eq!(notified_text(" ", &files), "a.png, b.pdf");
        assert_eq!(notified_text("see", &files), "see");
    }

    #[test]
    fn only_the_author_may_change_a_comment() {
        let me = Me {
            uuid: "u-1".into(),
            uid: "42".into(),
        };
        let mine = comment(json!({"id": "a", "content": "x", "author_id": "u-1", "created_at": 1}));
        let old_mine =
            comment(json!({"id": "b", "content": "x", "author_id": "42", "created_at": 1}));
        let theirs =
            comment(json!({"id": "c", "content": "x", "author_id": "u-2", "created_at": 1}));
        assert!(only_your_own(&me, &mine, "edit").is_ok());
        assert!(only_your_own(&me, &old_mine, "edit").is_ok());
        assert!(only_your_own(&me, &theirs, "delete").is_err());
    }

    #[test]
    fn an_empty_text_is_refused() {
        assert!(checked("  \n", 0).is_err());
        assert_eq!(checked("hi", 0).unwrap(), "hi");
        assert_eq!(checked("", 1).unwrap(), "");
    }

    #[test]
    fn the_summary_says_what_happened() {
        assert_eq!(
            summary(&json!({"row_id": "r", "comment_id": "c"})),
            "Added comment c to row r."
        );
        assert_eq!(
            summary(&json!({"comment_id": "c", "reply_to": "a"})),
            "Added reply c to a."
        );
        assert_eq!(
            summary(&json!({"comment_id": "c", "is_resolved": true, "changed": false})),
            "c is resolved already. Nothing was sent."
        );
        assert_eq!(
            summary(&json!({"comment_id": "c", "emoji": "👍", "reacted": false, "changed": true})),
            "Took 👍 off c."
        );
        assert_eq!(
            summary(&json!({"comment_id": "c", "deleted": ["r", "c"]})),
            "Deleted comment c and its 1 reply(ies)."
        );
    }
}
