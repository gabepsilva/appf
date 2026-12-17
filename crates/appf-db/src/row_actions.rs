use std::path::PathBuf;

use appf_core::b64::base64_encode;
use appf_core::collab_doc::COLLAB_TYPE_DOCUMENT;
use appf_core::collab_edit::{fetch_collab_doc, push_web_update, COLLAB_TYPE_DATABASE_ROW};
use appf_core::collab_fields::row_json;
use appf_core::collab_rows::{
    copy_row, creation_bytes, place_row, row_document_id, row_look, set_row_meta, views_with_row,
    InViews, RowCopy, RowLook, Spot, META_COVER, META_ICON,
};
use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::view_create::{delay_before_repeat, is_retry_later, new_id, restore_id};
use appf_core::{Ctx, Error, Method, Result};
use appf_folder::{check_emoji, check_web_address, cover_text, cover_value, upload_image};
use clap::{ArgGroup, Args};
use serde_json::{json, Value};
use tokio::time::Instant;
use yrs::{Doc, ReadTxn, Transact};

use crate::cmds::{details, resolve_database};
use crate::open::OpenDatabase;

const COLOR_COVER: i64 = 0;
const IMAGE_COVER: i64 = 1;
const BUILT_IN_COVER: i64 = 2;
const GRADIENT_COVER: i64 = 3;

#[derive(Debug, Args, Default)]
#[command(group(ArgGroup::new("spot").args(["before", "after"])))]
pub struct SpotArgs {
    #[arg(
        long,
        value_name = "ROW",
        help = "Put the row just above this row, as \"Insert record above\" does"
    )]
    pub before: Option<String>,
    #[arg(
        long,
        value_name = "ROW",
        help = "Put the row just below this row, as \"Insert record below\" does"
    )]
    pub after: Option<String>,
}

impl SpotArgs {
    pub fn spot(&self) -> Option<Spot> {
        match (&self.before, &self.after) {
            (Some(row), _) => Some(Spot::Before(row.clone())),
            (_, Some(row)) => Some(Spot::After(row.clone())),
            _ => None,
        }
    }
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("place").required(true).args(["before", "after"])))]
pub struct MoveArgs {
    #[arg(
        help = "PATH or view id of a database view; a database id does when the database has one view"
    )]
    pub view: String,
    #[arg(help = "Row id of the row to move")]
    pub row_id: String,
    #[arg(long, value_name = "ROW", help = "Put the row just above this row")]
    pub before: Option<String>,
    #[arg(long, value_name = "ROW", help = "Put the row just below this row")]
    pub after: Option<String>,
}

#[derive(Debug, Args)]
pub struct RowFavoriteArgs {
    #[arg(help = "Database id, or PATH / view id of a database view, such as a grid or a list")]
    pub db: String,
    #[arg(help = "Row id")]
    pub row_id: String,
    #[arg(long, help = "Take the row out of the Favorites")]
    pub remove: bool,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("look").required(true).args(["emoji", "remove"])))]
pub struct RowIconArgs {
    #[arg(help = "Database id, or PATH / view id of a database view, such as a grid or a list")]
    pub db: String,
    #[arg(help = "Row id")]
    pub row_id: String,
    #[arg(help = "One emoji, such as 🍎")]
    pub emoji: Option<String>,
    #[arg(long, help = "Remove the icon")]
    pub remove: bool,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("look").required(true).args(["color", "file", "url", "remove"])))]
pub struct RowCoverArgs {
    #[arg(help = "Database id, or PATH / view id of a database view, such as a grid or a list")]
    pub db: String,
    #[arg(help = "Row id")]
    pub row_id: String,
    #[arg(
        value_name = "COLOUR",
        help = "purple, pink, light-pink, orange, yellow, lime, green, aqua, blue, gray, or gradient1 to gradient10"
    )]
    pub color: Option<String>,
    #[arg(
        long,
        value_name = "FILE",
        help = "Upload this image and show it as the cover"
    )]
    pub file: Option<PathBuf>,
    #[arg(
        long,
        value_name = "URL",
        help = "Show the image at this web address as the cover"
    )]
    pub url: Option<String>,
    #[arg(long, help = "Remove the cover")]
    pub remove: bool,
}

pub fn row_cover_of(page_cover: &Value) -> Value {
    let cover_type = match str_field(page_cover, "type", "") {
        "color" => COLOR_COVER,
        "gradient" => GRADIENT_COVER,
        "built_in" => BUILT_IN_COVER,
        _ => IMAGE_COVER,
    };
    json!({
        "cover_type": cover_type,
        "data": page_cover.get("value").cloned().unwrap_or(Value::Null),
        "offset": page_cover.get("offset").cloned().unwrap_or(json!(0)),
    })
}

pub fn row_cover_text(cover: &Value) -> Option<String> {
    let kind = match cover.get("cover_type").and_then(Value::as_i64)? {
        COLOR_COVER => "color",
        GRADIENT_COVER => "gradient",
        BUILT_IN_COVER => "built_in",
        _ => "custom",
    };
    let value = match cover.get("data")? {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    cover_text(&json!({"type": kind, "value": value}))
}

pub fn look_json(look: &RowLook) -> (Value, Value) {
    (
        look.icon.as_deref().map_or(Value::Null, |icon| json!(icon)),
        look.cover.clone().unwrap_or(Value::Null),
    )
}

pub fn look_lines(look: &RowLook) -> Vec<String> {
    let cover = look.cover.as_ref().and_then(row_cover_text);
    vec![
        format!(
            "icon:  {}",
            term_safe_line(look.icon.as_deref().unwrap_or("-"))
        ),
        format!("cover: {}", term_safe_line(cover.as_deref().unwrap_or("-"))),
    ]
}

pub async fn read_look(ctx: &Ctx, ws: &str, row_id: &str) -> Result<RowLook> {
    let doc = fetch_collab_doc(&ctx.client, ws, row_id, COLLAB_TYPE_DATABASE_ROW).await?;
    Ok(row_look(&doc, row_id))
}

async fn row_of_database(ctx: &Ctx, ws: &str, db: &str, row_id: &str) -> Result<Doc> {
    let found = fetch_collab_doc(&ctx.client, ws, row_id, COLLAB_TYPE_DATABASE_ROW).await;
    let doc = found.map_err(|e| {
        Error::Other(format!(
            "Row {} was not found in database {db}: {e}",
            term_safe_line(row_id)
        ))
    })?;
    let row = row_json(&doc, row_id)?;
    if str_field(&row, "database_id", "") != db {
        return Err(Error::Validation(format!(
            "Row {} is not a row of database {db}.",
            term_safe_line(row_id)
        )));
    }
    Ok(doc)
}

async fn change_meta(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    row_id: &str,
    key: &str,
    value: &str,
) -> Result<()> {
    let doc = row_of_database(ctx, ws, db, row_id).await?;
    let since = doc.transact().state_vector();
    if set_row_meta(&doc, row_id, key, value)? {
        push_web_update(
            &ctx.client,
            ws,
            row_id,
            COLLAB_TYPE_DATABASE_ROW,
            &doc,
            &since,
        )
        .await?;
    }
    Ok(())
}

fn print_done(ctx: &Ctx, value: &Value, line: String) {
    if ctx.json {
        print_json(value);
    } else {
        println!("{}", term_safe_line(&line));
    }
}

pub fn row_page_body(database_id: &str, view_id: &str, row_id: &str) -> Value {
    json!({
        "document_id": row_document_id(row_id),
        "row_document_source": {
            "database_id": database_id,
            "database_view_id": view_id,
            "row_id": row_id,
        },
    })
}

pub fn row_title(row: &Value, primary: &str) -> String {
    match row.pointer("/cells").and_then(|cells| cells.get(primary)) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

pub async fn row_favorite(ctx: &Ctx, ws: &str, args: &RowFavoriteArgs) -> Result<()> {
    let db = resolve_database(ctx, ws, &args.db).await?;
    let row = &args.row_id;
    let page = row_document_id(row);
    let favorite_path = format!("/api/workspace/{ws}/page-view/{page}/favorite");
    if args.remove {
        let sent = ctx
            .send(
                Method::POST,
                &favorite_path,
                Some(json!({"is_favorite": false, "is_pinned": false})),
            )
            .await;
        if let Err(Error::Api { code: Some(-2), .. }) = sent {
            return Err(Error::Validation(format!(
                "Row {} is not in the favorites.",
                term_safe_line(row)
            )));
        }
        sent?;
        print_done(
            ctx,
            &json!({"row_id": row, "view_id": page, "is_favorite": false}),
            format!("removed row {row} from the favorites"),
        );
        return Ok(());
    }
    let open = OpenDatabase::open(ctx, ws, &db).await?;
    let view_id = match open.view_named(&args.db).await {
        Ok(view) => view.id.clone(),
        Err(_) => open
            .views
            .first()
            .map(|view| view.id.clone())
            .ok_or_else(|| Error::Other(format!("Database {db} has no view.")))?,
    };
    let found = details(ctx, ws, &db, std::slice::from_ref(row), false).await?;
    let Some(details) = found.iter().find(|found| str_field(found, "id", "") == row) else {
        return Err(Error::Validation(format!(
            "Row {} was not found in database {db}.",
            term_safe_line(row)
        )));
    };
    let primary = open
        .fields
        .iter()
        .find(|field| field.primary)
        .map(|field| field.name.as_str())
        .unwrap_or_default();
    let name = row_title(details, primary);
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{ws}/orphaned-view"),
        Some(row_page_body(&db, &view_id, row)),
    )
    .await?;
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{ws}/page-view/{page}/update-name"),
        Some(json!({"name": name})),
    )
    .await?;
    ctx.send(
        Method::POST,
        &favorite_path,
        Some(json!({"is_favorite": true, "is_pinned": true})),
    )
    .await?;
    print_done(
        ctx,
        &json!({"row_id": row, "view_id": page, "name": name, "is_favorite": true}),
        format!("added row {row} ({name}) to the favorites"),
    );
    Ok(())
}

pub async fn row_icon(ctx: &Ctx, ws: &str, args: &RowIconArgs) -> Result<()> {
    if let Some(emoji) = &args.emoji {
        check_emoji(emoji).map_err(|_| {
            Error::Validation(format!(
                "'{}' is not an emoji. Give one emoji, such as 🍎.",
                term_safe_line(emoji)
            ))
        })?;
    }
    let db = resolve_database(ctx, ws, &args.db).await?;
    let icon = args.emoji.as_deref().unwrap_or("");
    change_meta(ctx, ws, &db, &args.row_id, META_ICON, icon).await?;
    let row = &args.row_id;
    let line = match &args.emoji {
        Some(emoji) => format!("set the icon of row {row}: {emoji}"),
        None => format!("removed the icon of row {row}"),
    };
    print_done(ctx, &json!({"row_id": row, "icon": args.emoji}), line);
    Ok(())
}

pub async fn row_cover(ctx: &Ctx, ws: &str, args: &RowCoverArgs) -> Result<()> {
    let page_cover = match (&args.color, &args.url) {
        (Some(color), _) => Some(cover_value(color)?),
        (_, Some(url)) => {
            check_web_address(url)?;
            Some(json!({"type": "custom", "value": url, "offset": 0}))
        }
        _ => None,
    };
    let db = resolve_database(ctx, ws, &args.db).await?;
    let row = &args.row_id;
    let page_cover = match &args.file {
        Some(file) => {
            let url = upload_image(ctx, ws, &row_document_id(row), file).await?;
            Some(json!({"type": "custom", "value": url, "offset": 0}))
        }
        None => page_cover,
    };
    let cover = page_cover.as_ref().map(row_cover_of);
    let stored = cover.as_ref().map(Value::to_string).unwrap_or_default();
    change_meta(ctx, ws, &db, row, META_COVER, &stored).await?;
    let line = match cover.as_ref().and_then(row_cover_text) {
        Some(text) => format!("set the cover of row {row}: {text}"),
        None => format!("removed the cover of row {row}"),
    };
    print_done(ctx, &json!({"row_id": row, "cover": cover}), line);
    Ok(())
}

pub async fn row_move(ctx: &Ctx, ws: &str, args: &MoveArgs) -> Result<()> {
    let spot = match (&args.before, &args.after) {
        (Some(row), _) => Spot::Before(row.clone()),
        (_, Some(row)) => Spot::After(row.clone()),
        _ => {
            return Err(Error::Validation(
                "Give --before ROW or --after ROW.".into(),
            ))
        }
    };
    let db = resolve_database(ctx, ws, &args.view).await?;
    let open = OpenDatabase::open(ctx, ws, &db).await?;
    let view = open.view_named(&args.view).await?;
    let (view_id, name) = (view.id.clone(), view.name.clone());
    place_row(&open.doc, &db, &args.row_id, &spot, InViews::One(&view_id))?;
    open.save().await?;
    let (word, anchor) = match &spot {
        Spot::Before(row) => ("above", row),
        Spot::After(row) => ("below", row),
    };
    print_done(
        ctx,
        &json!({"row_id": args.row_id, "view_id": view_id, word: anchor}),
        format!(
            "moved row {} {word} row {anchor} in view {name:?}",
            args.row_id
        ),
    );
    Ok(())
}

pub async fn check_anchor(ctx: &Ctx, ws: &str, db: &str, spot: &Spot) -> Result<()> {
    let found = details(ctx, ws, db, &[spot.anchor().to_string()], false).await?;
    if found
        .iter()
        .any(|row| str_field(row, "id", "") == spot.anchor())
    {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "Row {} was not found in database {db}. No row was created.",
        term_safe_line(spot.anchor())
    )))
}

pub async fn place_new_row(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    row_id: &str,
    spot: &Spot,
) -> Result<Vec<String>> {
    let open = OpenDatabase::open(ctx, ws, db).await?;
    let placed = place_row(&open.doc, db, row_id, spot, InViews::AllWithTheAnchor)?;
    open.save().await?;
    Ok(placed)
}

async fn my_uid(ctx: &Ctx) -> Option<String> {
    let profile = ctx.get("/api/user/profile", &[]).await.ok()?;
    match profile.get("uid")? {
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

async fn document_of(ctx: &Ctx, ws: &str, db: &str, row_id: &str) -> Result<Option<Doc>> {
    let found = details(ctx, ws, db, &[row_id.to_string()], false).await?;
    let Some(row) = found.iter().find(|row| str_field(row, "id", "") == row_id) else {
        return Err(Error::Other(format!(
            "Row {} was not found in database {db}.",
            term_safe_line(row_id)
        )));
    };
    if row.get("has_doc").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let id = row_document_id(row_id);
    Ok(Some(
        fetch_collab_doc(&ctx.client, ws, &id, COLLAB_TYPE_DOCUMENT).await?,
    ))
}

async fn send_new_row(ctx: &Ctx, ws: &str, db: &str, body: &Value) -> Result<Value> {
    let path = format!("/api/workspace/{ws}/v2/database/{db}/row");
    let started = Instant::now();
    let mut refusals = 0;
    loop {
        match ctx.send(Method::POST, &path, Some(body.clone())).await {
            Ok(answer) => return Ok(answer),
            Err(error) if is_retry_later(&error) => {
                refusals += 1;
                match delay_before_repeat(refusals, started.elapsed()) {
                    Some(delay) => tokio::time::sleep(delay).await,
                    None => return Err(error),
                }
            }
            Err(error) => return Err(error),
        }
    }
}

pub async fn row_duplicate(ctx: &Ctx, ws: &str, db_arg: &str, source_id: &str) -> Result<()> {
    let db = resolve_database(ctx, ws, db_arg).await?;
    let (source, open, document, uid, restore) = tokio::join!(
        row_of_database(ctx, ws, &db, source_id),
        OpenDatabase::open(ctx, ws, &db),
        document_of(ctx, ws, &db, source_id),
        my_uid(ctx),
        restore_id(ctx, ws, &db),
    );
    let (source, open, document, restore) = (source?, open?, document?, restore?);
    let showing = views_with_row(&open.doc, &db, source_id)?;
    let source_view = open
        .views
        .iter()
        .find(|view| showing.contains(&view.id) && !view.is_inline)
        .or_else(|| open.views.iter().find(|view| showing.contains(&view.id)))
        .ok_or_else(|| {
            Error::Validation(format!(
                "Row {} is in no view of database {db}, so the web app cannot duplicate it.",
                term_safe_line(source_id)
            ))
        })?;
    let types: Vec<(String, i64)> = open
        .fields
        .iter()
        .map(|field| (field.id.clone(), field.field_type))
        .collect();
    let copy_id = uuid::Uuid::new_v4().to_string();
    let copy = copy_row(&RowCopy {
        source: &source,
        source_id,
        new_id: &copy_id,
        database_id: &db,
        field_types: &types,
        uid: uid.as_deref(),
        has_document: document.is_some(),
    })?;
    let mut row = json!({"row_id": copy_id, "collab": base64_encode(&creation_bytes(&copy))});
    if let Some(document) = &document {
        row["document"] = json!(base64_encode(&creation_bytes(document)));
    }
    let mut body = json!({
        "request_id": new_id(),
        "database_restore_id": restore,
        "source_view_id": source_view.id,
        "row": row,
        "position": {"kind": "after", "row_id": source_id},
        "position_view_ids": showing,
    });
    if document.is_some() {
        body["document_name"] = json!("");
    }
    send_new_row(ctx, ws, &db, &body).await?;
    print_done(
        ctx,
        &json!({"id": copy_id, "source_row_id": source_id, "views": showing}),
        format!("Duplicated row {source_id} as {copy_id}"),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_of_a_row_is_asked_for_with_its_source_as_the_web_app_does() {
        let row = "a0000008-0000-4000-8000-000000000008";
        let body = row_page_body(
            "a0000003-0000-4000-8000-000000000003",
            "a0000004-0000-4000-8000-000000000004",
            row,
        );
        assert_eq!(
            body,
            json!({
                "document_id": row_document_id(row),
                "row_document_source": {
                    "database_id": "a0000003-0000-4000-8000-000000000003",
                    "database_view_id": "a0000004-0000-4000-8000-000000000004",
                    "row_id": row,
                },
            })
        );
    }

    #[test]
    fn the_name_of_a_favorite_row_is_its_primary_cell() {
        let row = json!({"id": "r", "cells": {"Name": "Crash on start", "Done": false}});
        assert_eq!(row_title(&row, "Name"), "Crash on start");
        assert_eq!(row_title(&row, "Done"), "");
        assert_eq!(row_title(&json!({"id": "r"}), "Name"), "");
    }

    #[test]
    fn a_page_cover_becomes_a_row_cover_and_reads_back() {
        let tint = cover_value("green").expect("a colour");
        let cover = row_cover_of(&tint);
        assert_eq!(
            cover,
            json!({"cover_type": 0, "data": "appflowy_them_color_tint7", "offset": 0})
        );
        assert_eq!(row_cover_text(&cover).as_deref(), Some("colour green"));
        let gradient = row_cover_of(&cover_value("gradient3").expect("a gradient"));
        assert_eq!(gradient["cover_type"], json!(3));
        assert_eq!(row_cover_text(&gradient).as_deref(), Some("gradient3"));
        let image = row_cover_of(&json!({"type": "custom", "value": "https://example.com/a.png"}));
        assert_eq!(image["cover_type"], json!(1));
        assert_eq!(
            row_cover_text(&image).as_deref(),
            Some("image https://example.com/a.png")
        );
        let built_in = json!({"cover_type": 2, "data": 1});
        assert_eq!(
            row_cover_text(&built_in).as_deref(),
            Some("built-in image 1")
        );
    }

    #[test]
    fn the_spot_comes_from_before_or_after() {
        let none = SpotArgs::default();
        assert_eq!(none.spot(), None);
        let above = SpotArgs {
            before: Some("R".into()),
            after: None,
        };
        assert_eq!(above.spot(), Some(Spot::Before("R".into())));
        let below = SpotArgs {
            before: None,
            after: Some("R".into()),
        };
        assert_eq!(below.spot(), Some(Spot::After("R".into())));
    }
}
