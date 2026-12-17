use std::collections::HashMap;

use appf_core::collab_edit::*;
use appf_core::collab_fields::{row_json, CellChange, DatabaseField, NewCell};
use appf_core::ctx::is_uuid;
use appf_core::mention_lookup::{find_person, people_of, Person};
use appf_core::output::{str_field, term_safe_line};
use appf_core::{Ctx, Error, Result};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::cells::{display_cell, parse_cell_arg};
use crate::cmds::{all_row_ids, details, fetch_fields, items, primary_name};
use crate::open::change_cells_of_row;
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

pub async fn with_ids(
    ctx: &Ctx,
    ws: &str,
    raw_fields: &Value,
    fields: &[CellField],
    args: &CellArgs,
) -> Result<CellArgs> {
    let mut people: Option<Vec<Person>> = None;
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
                if number_in(option, "source_limit") == Some(1) && ids.len() > 1 {
                    return Err(Error::Validation(format!(
                        "Relation field {:?} takes one row only, not {}.",
                        field.name,
                        ids.len()
                    )));
                }
                json!(ids)
            }
            FIELD_TYPE_MEDIA => media_items(field, &raw)?,
            _ => {
                cell.push(arg.clone());
                continue;
            }
        };
        cell.push(format!("{}={value}", field.id));
    }
    Ok(CellArgs { cell })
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

fn media_kind(name: &str) -> i64 {
    let guess = mime_guess::from_path(name).first_or_octet_stream();
    match (guess.type_().as_str(), guess.subtype().as_str()) {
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
        _ => 0,
    }
}

fn media_items(field: &CellField, raw: &str) -> Result<Value> {
    let raw = raw.trim();
    if raw.starts_with("[{") {
        return serde_json::from_str(raw)
            .map_err(|e| Error::Validation(format!("Field {:?}: bad JSON ({e}).", field.name)));
    }
    let files = names_in(raw, |_| false)?
        .iter()
        .map(|url| {
            if !url.starts_with("https://") && !url.starts_with("http://") {
                return Err(Error::Validation(format!(
                    "Field {:?} holds files by their web address, not {url:?}. Upload a local file first with \
                     `appf file upload`, and give the address it prints.",
                    field.name
                )));
            }
            let path = url.split(['?', '#']).next().unwrap_or(url);
            let name = path.rsplit('/').next().filter(|name| !name.is_empty());
            let name = name.unwrap_or(url);
            let stored_on_a_server = url.contains("/api/file_storage/");
            Ok(json!({
                "id": Uuid::new_v4().to_string(),
                "name": name,
                "url": url,
                "upload_type": if stored_on_a_server { 2 } else { 1 },
                "file_type": media_kind(name),
            }))
        })
        .collect::<Result<Vec<Value>>>()?;
    Ok(json!(files))
}

pub async fn change_other_side(
    ctx: &Ctx,
    ws: &str,
    two_way: &TwoWay,
    row_id: &str,
    before: &[String],
    after: &[String],
) -> Result<()> {
    let gone = before.iter().filter(|id| !after.contains(id));
    let new = after.iter().filter(|id| !before.contains(id));
    for (related, linked) in gone.map(|id| (id, false)).chain(new.map(|id| (id, true))) {
        let change = async {
            let row = COLLAB_TYPE_DATABASE_ROW;
            let doc = fetch_collab_doc(&ctx.client, ws, related, row).await?;
            let mut ids = linked_rows(&row_json(&doc, related)?, &two_way.field_id);
            if ids.iter().any(|id| id == row_id) == linked {
                return Ok(0);
            }
            if linked {
                ids.push(row_id.to_string());
            } else {
                ids.retain(|id| id != row_id);
            }
            let cell = CellChange {
                field_id: two_way.field_id.clone(),
                field_type: FIELD_TYPE_RELATION,
                cell: NewCell::List(ids),
            };
            change_cells_of_row(ctx, ws, &two_way.database_id, related, &[cell]).await
        };
        change.await.map_err(|e| {
            Error::Other(format!(
                "The relation of row {} is set, but row {} on the other side of this two-way relation is not changed: {e}",
                term_safe_line(row_id),
                term_safe_line(related)
            ))
        })?;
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

    #[test]
    fn a_file_is_stored_with_its_name_and_kind() {
        let field = CellField {
            field_type: FIELD_TYPE_MEDIA,
            name: "Files".into(),
            ..relation()
        };
        let files = media_items(
            &field,
            "https://a.example/x/photo.png?v=1, https://b.example/api/file_storage/w/v1/blob/p/report.pdf",
        )
        .expect("files");
        let shown = |index: usize, key: &str| files[index][key].clone();
        assert_eq!(shown(0, "name"), json!("photo.png"));
        assert_eq!(shown(0, "file_type"), json!(1));
        assert_eq!(shown(0, "upload_type"), json!(1));
        assert_eq!(shown(1, "file_type"), json!(3));
        assert_eq!(shown(1, "upload_type"), json!(2));
        assert_eq!(media_items(&field, "").expect("none"), json!([]));
        let fault = media_items(&field, "photo.png").expect_err("no address");
        assert!(fault.to_string().contains("appf file upload"));
    }
}
