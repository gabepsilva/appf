use std::collections::HashMap;
use std::path::{Path, PathBuf};

use appf_core::collab_edit::*;
use appf_core::collab_fields::{database_fields, row_json, CellChange, DatabaseField, NewCell};
use appf_core::ctx::is_uuid;
use appf_core::mention_lookup::{find_person, people_of, Person};
use appf_core::output::{str_field, term_safe_line};
use appf_core::{Ctx, Error, Result};
use mime_guess::mime::Mime;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::cells::{display_cell, parse_cell_arg};
use crate::cmds::{all_row_ids, details, fetch_fields, items, primary_name};
use crate::open::change_cells_of_row;
use crate::row_comments::file_name;
use crate::setup::ONE_ONLY;
use crate::values::{number_in, text_in};
use crate::CellArgs;

#[derive(Debug, Clone, PartialEq)]
pub struct TwoWay {
    pub database_id: String,
    pub field_id: String,
}

fn option_of(field: &Value) -> &Value {
    field.get("type_option").unwrap_or(&Value::Null)
}

pub fn two_way_of(raw_fields: &Value, field_id: &str) -> Option<TwoWay> {
    let field = items(raw_fields)
        .iter()
        .find(|field| str_field(field, "id", "") == field_id)?;
    let option = option_of(field);
    let other_side = text_in(option, "reciprocal_field_id");
    (option.get("is_two_way") == Some(&json!(true)) && !other_side.is_empty()).then(|| TwoWay {
        database_id: text_in(option, "database_id").to_string(),
        field_id: other_side.to_string(),
    })
}

enum MediaFile {
    Listed(Value),
    Local(PathBuf),
}

impl MediaFile {
    fn before_upload(&self) -> Value {
        match self {
            MediaFile::Listed(item) => item.clone(),
            MediaFile::Local(path) => local_file(path, ""),
        }
    }
}

struct MediaCell {
    at: usize,
    field_id: String,
    files: Vec<MediaFile>,
}

pub struct Linked {
    checked: CellArgs,
    media: Vec<MediaCell>,
}

impl Linked {
    pub fn before_upload(&self) -> &CellArgs {
        &self.checked
    }

    pub fn uploads_a_file(&self) -> bool {
        self.media
            .iter()
            .flat_map(|cell| &cell.files)
            .any(|file| matches!(file, MediaFile::Local(_)))
    }

    pub async fn uploaded(mut self, ctx: &Ctx, ws: &str, view: &str) -> Result<CellArgs> {
        for cell in &self.media {
            let mut files = Vec::with_capacity(cell.files.len());
            for file in &cell.files {
                files.push(match file {
                    MediaFile::Listed(item) => item.clone(),
                    MediaFile::Local(path) => {
                        let (url, _) = appf_doc::ops::upload(ctx, ws, view, path).await?;
                        local_file(path, &url)
                    }
                });
            }
            self.checked.cell[cell.at] = format!("{}={}", cell.field_id, json!(files));
        }
        Ok(self.checked)
    }
}

pub async fn with_ids(
    ctx: &Ctx,
    ws: &str,
    raw_fields: &Value,
    fields: &[CellField],
    args: &CellArgs,
) -> Result<Linked> {
    let mut people: Option<Vec<Person>> = None;
    let mut media = Vec::new();
    let mut rows: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut cell = Vec::with_capacity(args.cell.len());
    for arg in &args.cell {
        let (key, raw) = parse_cell_arg(arg)?;
        let Ok(field) = field_for(fields, &key) else {
            cell.push(arg.clone());
            continue;
        };
        let value = match field.field_type {
            FIELD_TYPE_PERSON => {
                if people.is_none() && !raw.trim().is_empty() {
                    let path = format!("/api/workspace/{ws}/mentionable-person");
                    people = Some(people_of(&ctx.get(&path, &[]).await?));
                }
                people_ids(people.as_deref().unwrap_or_default(), &raw)?
            }
            FIELD_TYPE_RELATION => {
                let option = items(raw_fields)
                    .iter()
                    .find(|item| str_field(item, "id", "") == field.id)
                    .map_or(&Value::Null, option_of);
                let related = text_in(option, "database_id");
                if related.is_empty() {
                    return Err(Error::Validation(format!(
                        "Relation field {:?} links to no database yet. Set one with `appf db field set --relation`.",
                        field.name
                    )));
                }
                if !rows.contains_key(related) && !raw.trim().is_empty() {
                    rows.insert(related.to_string(), titles(ctx, ws, related).await?);
                }
                let known = rows.get(related).map(Vec::as_slice).unwrap_or_default();
                let ids = row_ids(known, &field.name, &raw)?;
                if number_in(option, "source_limit") == Some(ONE_ONLY) && ids.len() > 1 {
                    return Err(Error::Validation(format!(
                        "Relation field {:?} takes one row only, not {}. Nothing was changed. \
                         `appf db field set --limit none` takes the limit away.",
                        field.name,
                        ids.len()
                    )));
                }
                json!(ids)
            }
            FIELD_TYPE_MEDIA if raw.trim().starts_with("[{") => serde_json::from_str(raw.trim())
                .map_err(|e| {
                    Error::Validation(format!("Field {:?}: bad JSON ({e}).", field.name))
                })?,
            FIELD_TYPE_MEDIA => {
                let files = media_files(ctx, ws, field, &raw).await?;
                let shown: Vec<Value> = files.iter().map(MediaFile::before_upload).collect();
                media.push(MediaCell {
                    at: cell.len(),
                    field_id: field.id.clone(),
                    files,
                });
                json!(shown)
            }
            _ => {
                cell.push(arg.clone());
                continue;
            }
        };
        cell.push(format!("{}={value}", field.id));
    }
    Ok(Linked {
        checked: CellArgs { cell },
        media,
    })
}

pub fn names_in(raw: &str, is_known: impl Fn(&str) -> bool) -> Result<Vec<String>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if raw.starts_with('[') {
        return serde_json::from_str(raw)
            .map_err(|e| Error::Validation(format!("{raw:?} is not a JSON list of texts ({e}).")));
    }
    if is_known(raw) {
        return Ok(vec![raw.to_string()]);
    }
    Ok(raw
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect())
}

fn without_repeats(ids: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for id in ids {
        if !kept.contains(&id) {
            kept.push(id);
        }
    }
    kept
}

fn people_ids(people: &[Person], raw: &str) -> Result<Value> {
    let ids = names_in(raw, |name| find_person(people, name).is_ok())?
        .iter()
        .map(|name| Ok(find_person(people, name)?.id.clone()))
        .collect::<Result<Vec<String>>>()?;
    Ok(json!(without_repeats(ids)))
}

pub async fn titles(ctx: &Ctx, ws: &str, db: &str) -> Result<Vec<(String, String)>> {
    let (fields, ids) = tokio::join!(fetch_fields(ctx, ws, db), all_row_ids(ctx, ws, db));
    let (raw_fields, _) = fields?;
    let primary = primary_name(&raw_fields).unwrap_or_default().to_string();
    Ok(details(ctx, ws, db, &ids?, false)
        .await?
        .iter()
        .map(|row| {
            let title = row
                .get("cells")
                .and_then(|cells| cells.get(&primary))
                .map(display_cell)
                .unwrap_or_default();
            (str_field(row, "id", "").to_string(), title)
        })
        .collect())
}

fn row_ids(known: &[(String, String)], field_name: &str, raw: &str) -> Result<Vec<String>> {
    let titled = |name: &str| {
        let wanted = name.trim().to_lowercase();
        known
            .iter()
            .filter(|(_, title)| title.trim().to_lowercase() == wanted)
            .map(|(id, _)| id.clone())
            .collect::<Vec<String>>()
    };
    let ids = names_in(raw, |name| !titled(name).is_empty())?
        .iter()
        .map(|name| {
            if is_uuid(name) && known.iter().any(|(id, _)| id == name) {
                return Ok(name.clone());
            }
            match titled(name).as_slice() {
                [one] => Ok(one.clone()),
                [] => Err(Error::Validation(format!(
                    "The database of relation field {:?} has no row {name:?}. Give the title or the id of a row.",
                    field_name
                ))),
                many => Err(Error::Validation(format!(
                    "{} rows of the database of relation field {:?} are titled {name:?}. Give the row id instead: {}.",
                    many.len(),
                    field_name,
                    many.join(", ")
                ))),
            }
        })
        .collect::<Result<Vec<String>>>()?;
    Ok(without_repeats(ids))
}

pub async fn ids_named(
    ctx: &Ctx,
    ws: &str,
    field: &DatabaseField,
    raw: &str,
) -> Result<Vec<String>> {
    if field.field_type == FIELD_TYPE_RELATION {
        let related = text_in(&field.option, "database_id");
        let known = if related.is_empty() {
            Vec::new()
        } else {
            titles(ctx, ws, related).await?
        };
        return row_ids(&known, &field.name, raw);
    }
    let path = format!("/api/workspace/{ws}/mentionable-person");
    let answer = ctx.get(&path, &[]).await?;
    let people = people_of(&answer);
    let ids = people_ids(&people, raw)?;
    let by_number = field.field_type != FIELD_TYPE_PERSON;
    Ok(items(&ids)
        .iter()
        .filter_map(Value::as_str)
        .map(|id| {
            let member = items(answer.get("persons").unwrap_or(&Value::Null))
                .iter()
                .find(|person| str_field(person, "person_id", "") == id)
                .and_then(|person| person.get("uid"));
            match member {
                Some(Value::String(uid)) if by_number => uid.clone(),
                Some(Value::Number(uid)) if by_number => uid.to_string(),
                _ => id.to_string(),
            }
        })
        .collect())
}

const ANOTHER_KIND_OF_FILE: i64 = 0;

fn media_kind_of(kind: &Mime) -> i64 {
    match (kind.type_().as_str(), kind.subtype().as_str()) {
        ("image", _) => 1,
        ("video", _) => 5,
        ("audio", _) => 6,
        ("text", _) => 7,
        (
            "application",
            "zip" | "gzip" | "x-tar" | "x-7z-compressed" | "vnd.rar" | "x-rar-compressed",
        ) => 4,
        ("application", "pdf" | "msword" | "rtf") => 3,
        ("application", kind) if kind.contains("document") || kind.contains("ms-") => 3,
        _ => ANOTHER_KIND_OF_FILE,
    }
}

fn media_kind(name: &str) -> i64 {
    media_kind_of(&mime_guess::from_path(name).first_or_octet_stream())
}

fn media_item(name: &str, url: &str, kind: i64) -> Value {
    let stored_on_a_server = url.contains("/api/file_storage/");
    json!({
        "id": Uuid::new_v4().to_string(),
        "name": name,
        "url": url,
        "upload_type": if stored_on_a_server { 2 } else { 1 },
        "file_type": kind,
    })
}

async fn file_at_an_address(ctx: &Ctx, ws: &str, url: &str) -> Value {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().filter(|name| !name.is_empty());
    let name = name.unwrap_or(url);
    let kind = match media_kind(name) {
        ANOTHER_KIND_OF_FILE => type_of_a_file_stored_here(ctx, ws, url)
            .await
            .map_or(ANOTHER_KIND_OF_FILE, |kind| media_kind_of(&kind)),
        kind => kind,
    };
    media_item(name, url, kind)
}

async fn type_of_a_file_stored_here(ctx: &Ctx, ws: &str, url: &str) -> Option<Mime> {
    let (workspace, page, file_id) = appf_file::parse_file_url(url)?;
    if workspace != ws {
        return None;
    }
    let stored = appf_file::stored_type(ctx, ws, &page, &file_id).await?;
    stored.parse().ok()
}

fn local_file(path: &Path, url: &str) -> Value {
    let name = file_name(path);
    media_item(&name, url, media_kind(&name))
}

async fn media_files(ctx: &Ctx, ws: &str, field: &CellField, raw: &str) -> Result<Vec<MediaFile>> {
    let mut files = Vec::new();
    for given in names_in(raw, |_| false)? {
        let is_an_address = given.starts_with("https://") || given.starts_with("http://");
        files.push(if is_an_address {
            MediaFile::Listed(file_at_an_address(ctx, ws, &given).await)
        } else if Path::new(&given).is_file() {
            MediaFile::Local(PathBuf::from(given))
        } else {
            return Err(Error::Validation(format!(
                "Field {:?} takes a local file or the web address of a file, and {given:?} is neither: \
                 no such local file. Nothing was changed.",
                field.name
            )));
        });
    }
    Ok(files)
}

#[derive(Debug, PartialEq)]
struct LinksBack {
    rows: Vec<String>,
    pushed_out: Vec<String>,
}

fn links_back(
    current: &[String],
    row_id: &str,
    linked: bool,
    takes_one: bool,
) -> Option<LinksBack> {
    if current.iter().any(|id| id == row_id) == linked {
        return None;
    }
    let others = || current.iter().filter(|id| *id != row_id).cloned();
    Some(match (linked, takes_one) {
        (true, true) => LinksBack {
            rows: vec![row_id.to_string()],
            pushed_out: others().collect(),
        },
        (true, false) => LinksBack {
            rows: others().chain([row_id.to_string()]).collect(),
            pushed_out: Vec::new(),
        },
        (false, _) => LinksBack {
            rows: others().collect(),
            pushed_out: Vec::new(),
        },
    })
}

async fn takes_one_row(ctx: &Ctx, ws: &str, side: &TwoWay) -> Result<bool> {
    let db = &side.database_id;
    let doc = fetch_collab_doc(&ctx.client, ws, db, COLLAB_TYPE_DATABASE).await?;
    Ok(database_fields(&doc, db)?
        .iter()
        .find(|field| field.id == side.field_id)
        .is_some_and(|field| number_in(&field.option, "source_limit") == Some(ONE_ONLY)))
}

async fn change_link(
    ctx: &Ctx,
    ws: &str,
    side: &TwoWay,
    holder: &str,
    row_id: &str,
    linked: bool,
    takes_one: bool,
) -> Result<Vec<String>> {
    let doc = fetch_collab_doc(&ctx.client, ws, holder, COLLAB_TYPE_DATABASE_ROW).await?;
    let current = linked_rows(&row_json(&doc, holder)?, &side.field_id);
    let Some(after) = links_back(&current, row_id, linked, takes_one) else {
        return Ok(Vec::new());
    };
    let cell = CellChange {
        field_id: side.field_id.clone(),
        field_type: FIELD_TYPE_RELATION,
        cell: NewCell::List(after.rows),
    };
    change_cells_of_row(ctx, ws, &side.database_id, holder, &[cell]).await?;
    Ok(after.pushed_out)
}

pub async fn change_other_side(
    ctx: &Ctx,
    ws: &str,
    this_side: &TwoWay,
    other_side: &TwoWay,
    row_id: &str,
    before: &[String],
    after: &[String],
) -> Result<()> {
    let not_changed = |holder: &str, e: Error| {
        Error::Other(format!(
            "The relation of row {} is set, but row {} on the other side of this two-way relation is not changed: {e}",
            term_safe_line(row_id),
            term_safe_line(holder)
        ))
    };
    for related in before.iter().filter(|id| !after.contains(id)) {
        change_link(ctx, ws, other_side, related, row_id, false, false)
            .await
            .map_err(|e| not_changed(related, e))?;
    }
    let new: Vec<&String> = after.iter().filter(|id| !before.contains(id)).collect();
    let Some(first) = new.first() else {
        return Ok(());
    };
    let takes_one = takes_one_row(ctx, ws, other_side)
        .await
        .map_err(|e| not_changed(first, e))?;
    for related in new {
        let pushed_out = change_link(ctx, ws, other_side, related, row_id, true, takes_one)
            .await
            .map_err(|e| not_changed(related, e))?;
        for row in &pushed_out {
            change_link(ctx, ws, this_side, row, related, false, false)
                .await
                .map_err(|e| {
                    Error::Other(format!(
                        "Row {} links to row {} now, in place of row {}, but row {} still shows its old link: {e}",
                        term_safe_line(related),
                        term_safe_line(row_id),
                        term_safe_line(row),
                        term_safe_line(row)
                    ))
                })?;
        }
    }
    Ok(())
}

pub fn linked_rows(row: &Value, field_id: &str) -> Vec<String> {
    let data = row
        .get("cells")
        .and_then(|cells| cells.get(field_id))
        .and_then(|cell| cell.get("data"));
    let from_text;
    let list = match data {
        Some(Value::String(text)) => {
            from_text = serde_json::from_str::<Value>(text).unwrap_or_default();
            items(&from_text)
        }
        Some(list) => items(list),
        None => &[],
    };
    list.iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relation() -> CellField {
        CellField {
            id: "r".into(),
            name: "Items".into(),
            field_type: FIELD_TYPE_RELATION,
            content: Value::Null,
        }
    }

    fn known() -> Vec<(String, String)> {
        [
            ("11111111-1111-4111-8111-111111111111", "Apple"),
            ("22222222-2222-4222-8222-222222222222", "Salt, fine"),
            ("33333333-3333-4333-8333-333333333333", "Pear"),
            ("44444444-4444-4444-8444-444444444444", "pear"),
        ]
        .map(|(id, title)| (id.to_string(), title.to_string()))
        .to_vec()
    }

    #[test]
    fn a_new_link_pushes_the_old_one_out_of_a_side_that_takes_one_row() {
        let ids = |list: &[&str]| list.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
        let back = |current: &[&str], linked, takes_one| {
            links_back(&ids(current), "new", linked, takes_one)
                .map(|after| (after.rows, after.pushed_out))
        };
        assert_eq!(
            back(&["a", "b"], true, true),
            Some((ids(&["new"]), ids(&["a", "b"])))
        );
        assert_eq!(
            back(&["a"], true, false),
            Some((ids(&["a", "new"]), ids(&[])))
        );
        assert_eq!(
            back(&["a", "new"], false, true),
            Some((ids(&["a"]), ids(&[])))
        );
        assert_eq!(back(&["new"], true, true), None);
        assert_eq!(back(&["a"], false, true), None);
    }

    #[test]
    fn related_rows_are_found_by_title_or_id() {
        let ids = |raw: &str| row_ids(&known(), "Items", raw).map_err(|e| e.to_string());
        assert_eq!(
            ids("apple, 33333333-3333-4333-8333-333333333333, Apple"),
            Ok(vec![known()[0].0.clone(), known()[2].0.clone()])
        );
        assert_eq!(ids("Salt, fine"), Ok(vec![known()[1].0.clone()]));
        assert_eq!(
            ids("[\"Salt, fine\", \"Apple\"]"),
            Ok(vec![known()[1].0.clone(), known()[0].0.clone()])
        );
        assert_eq!(ids(" "), Ok(Vec::new()));
        assert!(ids("Plum").unwrap_err().contains("no row \"Plum\""));
        assert!(ids("Pear").unwrap_err().contains("2 rows"));
    }

    fn media() -> CellField {
        CellField {
            field_type: FIELD_TYPE_MEDIA,
            name: "Files".into(),
            ..relation()
        }
    }

    const WS: &str = "a0000001-0000-4000-8000-000000000001";
    const VIEW: &str = "a0000002-0000-4000-8000-000000000002";

    async fn ctx(server: &httpmock::MockServer) -> Ctx {
        let client = appf_core::AppFlowyClient::new(None, None, server.base_url());
        client.set_access_token(Some("t".into())).await;
        Ctx::for_test(client, false, Some(WS.into()))
    }

    fn person() -> CellField {
        CellField {
            id: "p".into(),
            field_type: FIELD_TYPE_PERSON,
            name: "Owner".into(),
            ..relation()
        }
    }

    async fn linked(server: &httpmock::MockServer, cells: &[String]) -> Result<Vec<String>> {
        let ctx = ctx(server).await;
        let args = CellArgs {
            cell: cells.to_vec(),
        };
        let linked = with_ids(&ctx, WS, &Value::Null, &[media(), person()], &args).await?;
        Ok(linked.uploaded(&ctx, WS, VIEW).await?.cell)
    }

    async fn files(server: &httpmock::MockServer, raw: &str) -> Result<Value> {
        let cells = linked(server, &[format!("Files={raw}")]).await?;
        let stored = cells[0].strip_prefix("r=").expect("the id of the field");
        Ok(serde_json::from_str(stored).expect("a JSON list"))
    }

    async fn any_upload(server: &httpmock::MockServer) -> httpmock::Mock<'_> {
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::PUT);
                then.status(200)
                    .json_body(json!({"code": 0, "data": {"file_id": "abc123"}}));
            })
            .await
    }

    fn a_photo(folder: &tempfile::TempDir) -> String {
        let photo = folder.path().join("photo.jpg");
        std::fs::write(&photo, "a photo").expect("written");
        photo.to_string_lossy().into_owned()
    }

    #[tokio::test]
    async fn no_file_is_uploaded_when_a_later_file_of_the_cell_is_no_local_file() {
        let server = httpmock::MockServer::start_async().await;
        let upload = any_upload(&server).await;
        let folder = tempfile::tempdir().expect("a folder");
        let fault = files(&server, &format!("{},no-such-photo.png", a_photo(&folder)))
            .await
            .expect_err("refused");
        assert!(fault.to_string().contains("no such local file"), "{fault}");
        assert_eq!(upload.calls_async().await, 0);
    }

    #[tokio::test]
    async fn no_file_is_uploaded_when_a_later_cell_names_a_person_nobody_is() {
        let server = httpmock::MockServer::start_async().await;
        let upload = any_upload(&server).await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::GET)
                    .path(format!("/api/workspace/{WS}/mentionable-person"));
                then.status(200)
                    .json_body(json!({"code": 0, "data": {"persons": []}}));
            })
            .await;
        let folder = tempfile::tempdir().expect("a folder");
        let cells = [format!("Files={}", a_photo(&folder)), "Owner=Nobody".into()];
        linked(&server, &cells).await.expect_err("refused");
        assert_eq!(upload.calls_async().await, 0);
    }

    #[tokio::test]
    async fn a_file_at_an_address_is_stored_with_its_name_and_kind() {
        let server = httpmock::MockServer::start_async().await;
        let files = |raw: &'static str| files(&server, raw);
        let stored = files(
            "https://a.example/x/photo.png?v=1, https://b.example/api/file_storage/w/v1/blob/p/report.pdf",
        )
        .await
        .expect("files");
        let shown = |index: usize, key: &str| stored[index][key].clone();
        assert_eq!(shown(0, "name"), json!("photo.png"));
        assert_eq!(shown(0, "file_type"), json!(1));
        assert_eq!(shown(0, "upload_type"), json!(1));
        assert_eq!(shown(1, "file_type"), json!(3));
        assert_eq!(shown(1, "upload_type"), json!(2));
        assert_eq!(files("").await.expect("none"), json!([]));
    }

    #[tokio::test]
    async fn a_local_file_is_uploaded_and_stored_with_its_own_name_and_kind() {
        let server = httpmock::MockServer::start_async().await;
        let upload = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::PUT)
                    .path(format!("/api/file_storage/{WS}/v1/blob/{VIEW}"))
                    .header("content-type", "image/jpeg")
                    .body("a photo");
                then.status(200)
                    .json_body(json!({"code": 0, "data": {"file_id": "abc123=."}}));
            })
            .await;
        let folder = tempfile::tempdir().expect("a folder");
        let stored = files(&server, &a_photo(&folder)).await.expect("files");
        upload.assert_async().await;
        let address = format!("/api/file_storage/{WS}/v1/blob/{VIEW}/abc123=.");
        assert_eq!(stored.as_array().map(Vec::len), Some(1));
        assert_eq!(stored[0]["name"], json!("photo.jpg"));
        assert_eq!(stored[0]["file_type"], json!(1));
        assert_eq!(stored[0]["upload_type"], json!(2));
        assert_eq!(stored[0]["url"], json!(server.url(address)));
    }

    #[tokio::test]
    async fn what_is_no_local_file_and_no_address_is_refused_before_any_upload() {
        let server = httpmock::MockServer::start_async().await;
        let any_request = server.mock_async(|_, then| {
            then.status(200);
        });
        let any_request = any_request.await;
        let fault = files(&server, "no-such-photo.png")
            .await
            .expect_err("refused");
        assert!(fault.to_string().contains("no such local file"), "{fault}");
        assert!(fault.to_string().contains("\"Files\""), "{fault}");
        assert_eq!(any_request.calls_async().await, 0);
    }

    #[tokio::test]
    async fn a_stored_file_whose_address_has_no_ending_takes_the_kind_the_server_holds() {
        let server = httpmock::MockServer::start_async().await;
        let page = "a0000003-0000-4000-8000-000000000003";
        let asked = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::GET).path(format!(
                    "/api/file_storage/{WS}/v1/metadata/{page}/abc123%3D."
                ));
                then.status(200)
                    .json_body(json!({"code": 0, "data": {"file_type": "image/jpeg"}}));
            })
            .await;
        let address = server.url(format!("/api/file_storage/{WS}/v1/blob/{page}/abc123%3D."));
        let stored = files(&server, &address).await.expect("files");
        asked.assert_async().await;
        assert_eq!(stored[0]["file_type"], json!(1));
        assert_eq!(stored[0]["upload_type"], json!(2));
        assert_eq!(stored[0]["url"], json!(address));
    }

    #[tokio::test]
    async fn a_stored_file_whose_name_gives_the_kind_asks_nothing_of_the_server() {
        let server = httpmock::MockServer::start_async().await;
        let any_request = server.mock_async(|_, then| {
            then.status(200)
                .json_body(json!({"code": 0, "data": {"file_type": "image/png"}}));
        });
        let any_request = any_request.await;
        let address = server.url(format!("/api/file_storage/{WS}/v1/blob/{VIEW}/notes.pdf"));
        let stored = files(&server, &address).await.expect("files");
        assert_eq!(stored[0]["file_type"], json!(3));
        assert_eq!(any_request.calls_async().await, 0);
    }

    #[tokio::test]
    async fn a_file_of_a_kind_nobody_knows_is_another_kind_of_file() {
        let server = httpmock::MockServer::start_async().await;
        let odd = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::GET)
                    .path_includes("/metadata/");
                then.status(200).json_body(
                    json!({"code": 0, "data": {"file_type": "application/octet-stream"}}),
                );
            })
            .await;
        let here = server.url(format!("/api/file_storage/{WS}/v1/blob/{VIEW}/abc123"));
        let elsewhere = "https://b.example/api/file_storage/w/v1/blob/p/abc123%3D.";
        let stored = files(&server, &format!("{here},{elsewhere}"))
            .await
            .expect("files");
        assert_eq!(stored[0]["file_type"], json!(0));
        assert_eq!(stored[1]["file_type"], json!(0));
        assert_eq!(odd.calls_async().await, 1);
    }
}
