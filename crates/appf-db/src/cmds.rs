use appf_core::client::path_segment;
use appf_core::collab_edit::{self, CellField};
use appf_core::collab_fields::row_json;
use appf_core::collab_rows::Spot;
use appf_core::ctx::is_uuid;
use appf_core::output::{layout_name, print_json, print_table, str_field, term_safe_line};
use appf_core::reminders::local_zone;
use appf_core::{Ctx, Error, Method, Result};
use appf_doc::ops::{AppendFailed, BodyWritten, ReadText};
use serde_json::{json, Map, Value};
use uuid::Uuid;
use yrs::{Doc, ReadTxn, Transact};

use crate::about;
use crate::cells::{cell_value, display_cell, normalize_fields, parse_cell_arg, short};
use crate::date_reminders::{self, AskedReminder, DateReminder, ReminderArgs, YourReminders};
use crate::fields;
use crate::kinds::{field_type_id, field_type_name};
use crate::links::{self, TwoWay};
use crate::row_actions;
use crate::rows::{self, CELL_WIDTH};
use crate::setup::SetupArgs;
use crate::two_way::TwoWayArgs;
use crate::upsert_key::{self, UpsertKey};
use crate::views;
use crate::{CellArgs, DbCmd, FieldCmd, OptionCmd, RowCmd};

const SETTINGS_WIDTH: usize = 80;

pub async fn run(ctx: &Ctx, cmd: DbCmd) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    match cmd {
        DbCmd::List => list(ctx, &ws).await,
        DbCmd::Fields(a) => {
            let (db, view) = database_and_view(ctx, &ws, &a.db).await?;
            let place = InView {
                ws: &ws,
                db: &db,
                view: &view,
            };
            show_fields(ctx, &place).await
        }
        DbCmd::Rows(a) => rows::list(ctx, &ws, &a).await,
        DbCmd::Filter(filter) => views::run_filter(ctx, &ws, filter).await,
        DbCmd::Sort(sort) => views::run_sort(ctx, &ws, sort).await,
        DbCmd::Form(form) => views::run_form(ctx, &ws, form).await,
        DbCmd::View(view) => crate::tabs::run(ctx, &ws, view).await,
        DbCmd::Template(cmd) => crate::templates::run(ctx, &ws, cmd).await,
        DbCmd::Row(row) => match row {
            RowCmd::Get { db, row_id } => {
                row_actions::need_a_row_id(&db, &row_id)?;
                let (db, view) = database_and_view(ctx, &ws, &db).await?;
                rows::get(ctx, &ws, &db, &view, &row_id).await
            }
            RowCmd::Add {
                db: db_arg,
                cells,
                reminders,
                doc_file,
                doc,
                template,
                spot,
            } => {
                if let Some(spot) = spot.spot() {
                    row_actions::need_a_row_id(&db_arg, spot.anchor())?;
                }
                let (db, view) = database_and_view(ctx, &ws, &db_arg).await?;
                let doc = read_doc(doc_file, doc)?;
                let target = RowTarget {
                    ws: &ws,
                    db: &db,
                    db_arg: &db_arg,
                    view: &view,
                };
                match template {
                    Some(template) => {
                        let start =
                            crate::templates::from_template(ctx, &ws, &db, &template, &cells, doc)
                                .await?;
                        row_add(
                            ctx,
                            &target,
                            &start.cells,
                            &reminders,
                            start.doc,
                            spot.spot(),
                        )
                        .await
                    }
                    None => row_add(ctx, &target, &cells, &reminders, doc, spot.spot()).await,
                }
            }
            RowCmd::Upsert {
                db,
                key,
                raw_key,
                cells,
                doc_file,
                doc,
            } => {
                let (db, view) = database_and_view(ctx, &ws, &db).await?;
                let doc = read_doc(doc_file, doc)?;
                let place = InView {
                    ws: &ws,
                    db: &db,
                    view: &view,
                };
                row_upsert(ctx, &place, &key, raw_key, &cells, doc).await
            }
            RowCmd::Set {
                db: db_arg,
                row_id,
                cells,
                reminders,
            } => {
                row_actions::need_a_row_id(&db_arg, &row_id)?;
                let (db, view) = database_and_view(ctx, &ws, &db_arg).await?;
                let target = RowTarget {
                    ws: &ws,
                    db: &db,
                    db_arg: &db_arg,
                    view: &view,
                };
                row_set(ctx, &target, &row_id, &cells, &reminders).await
            }
            RowCmd::Rm { db, row_ids, yes } => {
                for row in &row_ids {
                    row_actions::need_a_row_id(&db, row)?;
                }
                let db = resolve_database(ctx, &ws, &db).await?;
                row_rm(ctx, &ws, &db, &row_ids, yes).await
            }
            RowCmd::Comment(comment) => crate::row_comments::run(ctx, comment).await,
            RowCmd::Move(args) => row_actions::row_move(ctx, &ws, &args).await,
            RowCmd::Duplicate { db, row_id } => {
                row_actions::row_duplicate(ctx, &ws, &db, &row_id).await
            }
            RowCmd::Favorite(args) => row_actions::row_favorite(ctx, &ws, &args).await,
            RowCmd::Icon(args) => row_actions::row_icon(ctx, &ws, &args).await,
            RowCmd::Cover(args) => row_actions::row_cover(ctx, &ws, &args).await,
        },
        DbCmd::Field(field) => match field {
            FieldCmd::Add {
                db,
                name,
                field_type,
                before,
                after,
                setup,
                two_way,
            } => {
                let db = resolve_database(ctx, &ws, &db).await?;
                let spot = match (before, after) {
                    (Some(anchor), _) => Some(Spot::Before(anchor)),
                    (_, Some(anchor)) => Some(Spot::After(anchor)),
                    _ => None,
                };
                let Some(spot) = spot else {
                    field_add(ctx, &ws, &db, &name, &field_type, &setup, &two_way).await?;
                    return Ok(());
                };
                let anchor = crate::columns::insert_spot(ctx, &ws, &db, &spot).await?;
                let id = field_add(ctx, &ws, &db, &name, &field_type, &setup, &two_way).await?;
                crate::columns::place_in_every_view(ctx, &ws, &db, &id, &anchor)
                    .await
                    .map_err(|e| {
                        Error::Other(format!(
                            "The field {name:?} ({id}) was made, but not put in its place: {e}. \
                             Move it with `appf db field move`."
                        ))
                    })
            }
            FieldCmd::Set {
                db,
                field,
                setup,
                two_way,
                one_way,
                yes,
            } => {
                if (two_way.two_way || one_way) && !setup.is_empty() {
                    return Err(Error::Validation(
                        "Give --two-way or --one-way without other settings. To change the database a relation \
                         links to, run --relation first, then --two-way. Nothing was changed."
                            .into(),
                    ));
                }
                if two_way.two_way {
                    crate::two_way::set_two_way(ctx, &ws, &db, &field, &two_way).await
                } else if one_way {
                    crate::two_way::set_one_way(ctx, &ws, &db, &field, yes).await
                } else {
                    fields::set(ctx, &ws, &db, &field, &setup).await
                }
            }
            FieldCmd::Type {
                db,
                field,
                new_type,
                setup,
            } => fields::change_type(ctx, &ws, &db, &field, &new_type, &setup).await,
            FieldCmd::Hide {
                db,
                field,
                all_views,
            } => fields::set_visible(ctx, &ws, &db, &field, all_views, false).await,
            FieldCmd::Show {
                db,
                field,
                all_views,
            } => fields::set_visible(ctx, &ws, &db, &field, all_views, true).await,
            FieldCmd::Move { db, field, place } => {
                crate::columns::move_field(ctx, &ws, &db, &field, &place).await
            }
            FieldCmd::Width { db, field, pixels } => {
                crate::columns::width(ctx, &ws, &db, &field, pixels).await
            }
            FieldCmd::Wrap { db, field, switch } => {
                crate::columns::wrap(ctx, &ws, &db, &field, switch).await
            }
            FieldCmd::Clear { db, field, yes } => fields::clear(ctx, &ws, &db, &field, yes).await,
            FieldCmd::Duplicate { db, field, name } => {
                fields::duplicate(ctx, &ws, &db, &field, name.as_deref()).await
            }
            FieldCmd::Rm { db, field, yes } => {
                let (db, view) = database_and_view(ctx, &ws, &db).await?;
                let place = InView {
                    ws: &ws,
                    db: &db,
                    view: &view,
                };
                field_rm(ctx, &place, &field, yes).await
            }
            FieldCmd::Option(OptionCmd::Add { db, field, names }) => {
                let (db, view) = database_and_view(ctx, &ws, &db).await?;
                let place = InView {
                    ws: &ws,
                    db: &db,
                    view: &view,
                };
                option_add(ctx, &place, &field, &names).await
            }
            FieldCmd::Option(OptionCmd::List { db, field }) => {
                crate::options::list(ctx, &ws, &db, &field).await
            }
            FieldCmd::Option(OptionCmd::Move {
                db,
                field,
                option,
                place,
            }) => crate::options::move_to(ctx, &ws, &db, &field, &option, &place).await,
            FieldCmd::Option(OptionCmd::Rename {
                db,
                field,
                option,
                new_name,
            }) => crate::options::rename(ctx, &ws, &db, &field, &option, &new_name).await,
            FieldCmd::Option(OptionCmd::Color {
                db,
                field,
                option,
                color,
            }) => crate::options::color(ctx, &ws, &db, &field, &option, &color).await,
            FieldCmd::Option(OptionCmd::Rm {
                db,
                field,
                options,
                yes,
            }) => crate::options::rm(ctx, &ws, &db, &field, &options, yes).await,
            FieldCmd::Rename {
                db,
                field,
                new_name,
            } => {
                let (db, view) = database_and_view(ctx, &ws, &db).await?;
                let place = InView {
                    ws: &ws,
                    db: &db,
                    view: &view,
                };
                field_rename(ctx, &place, &field, &new_name).await
            }
        },
    }
}

pub(crate) fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn read_doc(file: Option<std::path::PathBuf>, text: Option<String>) -> Result<Option<String>> {
    match file {
        Some(path) => std::fs::read_to_string(&path)
            .map(Some)
            .map_err(|e| Error::Other(format!("Cannot read {}: {e}", path.display()))),
        None => Ok(text),
    }
}

pub async fn resolve_database(ctx: &Ctx, ws: &str, arg: &str) -> Result<String> {
    Ok(database_and_view(ctx, ws, arg).await?.0)
}

pub(crate) async fn database_and_view(ctx: &Ctx, ws: &str, arg: &str) -> Result<(String, String)> {
    let (id, view) = find_database(ctx, ws, arg).await?;
    if !path_segment(&id).is_ok_and(|encoded| encoded == id) {
        return Err(Error::Other(format!(
            "The server sent a database id for '{arg}' that cannot go into a request path; appf does not use it."
        )));
    }
    Ok((id, view))
}

async fn find_database(ctx: &Ctx, ws: &str, arg: &str) -> Result<(String, String)> {
    let list_path = format!("/api/workspace/{ws}/database");
    let databases = ctx.get(&list_path, &[]);
    let find = |list: &Value, token: &str| -> Option<String> {
        items(list).iter().find_map(|db| {
            let id = str_field(db, "id", "");
            let by_id = id == token;
            let by_view = items(db.get("views").unwrap_or(&Value::Null))
                .iter()
                .any(|v| str_field(v, "view_id", "") == token);
            (by_id || by_view).then(|| id.to_string())
        })
    };
    let trimmed = arg.trim_matches('/');
    let from_extra = |n: &Value| {
        n.get("extra")
            .and_then(|e| e.get("database_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    if is_uuid(trimmed) {
        let list = databases.await?;
        if let Some(id) = find(&list, trimmed) {
            return Ok((id, trimmed.to_string()));
        }
        let Ok(node) = ctx.resolve_path(ws, Some(trimmed)).await else {
            return Ok((trimmed.to_string(), trimmed.to_string()));
        };
        let found = from_extra(&node).ok_or_else(|| {
            Error::Other(format!(
                "'{trimmed}' is the id of a {}, and it names no database. Give the PATH of the database, \
                 or an id from `appf db list`.",
                layout_name(&node)
            ))
        })?;
        return Ok((found, trimmed.to_string()));
    }
    let (list, node) = tokio::join!(databases, ctx.resolve_path(ws, Some(arg)));
    let (list, node) = (list?, node?);
    let view_id = str_field(&node, "view_id", "");
    let from_children = || {
        items(node.get("children").unwrap_or(&Value::Null))
            .iter()
            .find_map(from_extra)
    };
    find(&list, view_id)
        .or_else(|| from_extra(&node))
        .or_else(from_children)
        .map(|id| (id, view_id.to_string()))
        .ok_or_else(|| {
            Error::Other(format!(
                "'{arg}' is a {} and not a database view. Run `appf db list` to see the databases.",
                layout_name(&node)
            ))
        })
}

async fn list(ctx: &Ctx, ws: &str) -> Result<()> {
    let data = ctx
        .get(&format!("/api/workspace/{ws}/database"), &[])
        .await?;
    if ctx.json {
        print_json(&data);
        return Ok(());
    }
    if items(&data).is_empty() {
        println!("No databases in this workspace.");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = items(&data)
        .iter()
        .map(|db| {
            let views: Vec<String> = items(db.get("views").unwrap_or(&Value::Null))
                .iter()
                .map(|v| format!("{} ({})", str_field(v, "name", "?"), layout_name(v)))
                .collect();
            vec![str_field(db, "id", "?").to_string(), views.join(", ")]
        })
        .collect();
    print_table(&["DATABASE", "VIEWS"], &rows);
    Ok(())
}

fn with_cell_fields(raw: Value) -> (Value, Vec<CellField>) {
    let parsed = collab_edit::parse_fields(&normalize_fields(&raw));
    (raw, parsed)
}

pub(crate) async fn fetch_fields(ctx: &Ctx, ws: &str, db: &str) -> Result<(Value, Vec<CellField>)> {
    let raw = ctx.client.get_database_fields(ws, db).await?;
    Ok(with_cell_fields(raw))
}

pub(crate) struct InView<'a> {
    pub ws: &'a str,
    pub db: &'a str,
    pub view: &'a str,
}

pub(crate) async fn fetch_fields_of_view(
    ctx: &Ctx,
    place: &InView<'_>,
) -> Result<(Value, Vec<CellField>)> {
    let (raw, order) = fields_and_view_order(ctx, place).await;
    Ok(with_cell_fields(in_the_order_of_the_view(raw?, order)?))
}

async fn fields_to_list(ctx: &Ctx, place: &InView<'_>) -> Result<Value> {
    let (raw, order) = fields_and_view_order(ctx, place).await;
    Ok(in_order(raw?, &order.unwrap_or_default()))
}

async fn fields_and_view_order(
    ctx: &Ctx,
    place: &InView<'_>,
) -> (Result<Value>, Result<Vec<String>>) {
    let (ws, db) = (place.ws, place.db);
    tokio::join!(
        ctx.client.get_database_fields(ws, db),
        crate::columns::field_ids_in_view_order(ctx, ws, db, place.view),
    )
}

fn two_fields_share_a_name(raw: &Value) -> bool {
    let names: Vec<&str> = items(raw)
        .iter()
        .map(|field| str_field(field, "name", "").trim())
        .collect();
    (1..names.len()).any(|at| names[..at].contains(&names[at]))
}

fn in_the_order_of_the_view(raw: Value, order: Result<Vec<String>>) -> Result<Value> {
    match order {
        Ok(order) => Ok(in_order(raw, &order)),
        Err(_) if !two_fields_share_a_name(&raw) => Ok(raw),
        Err(e) => Err(Error::Other(format!(
            "Two fields of this database have the same name, and the order of the fields in the view, \
             which says what a name means, could not be read: {e}. Nothing was written."
        ))),
    }
}

fn type_name(field: &Value) -> String {
    match field.get("field_type") {
        Some(Value::String(s)) => s.clone(),
        _ => match field.get("field_type_id").and_then(Value::as_i64) {
            Some(id) => format!("type {id}"),
            None => "?".into(),
        },
    }
}

fn in_order(raw: Value, order: &[String]) -> Value {
    let Value::Array(mut listed) = raw else {
        return raw;
    };
    let place = |field: &Value| {
        let id = str_field(field, "id", "");
        order
            .iter()
            .position(|known| known == id)
            .unwrap_or(order.len())
    };
    listed.sort_by_key(place);
    Value::Array(listed)
}

async fn show_fields(ctx: &Ctx, place: &InView<'_>) -> Result<()> {
    let ws = place.ws;
    let raw = fields_to_list(ctx, place).await?;
    if ctx.json {
        print_json(&about::with_readable_formulas(raw));
        return Ok(());
    }
    let settings = about::settings(ctx, ws, &raw).await?;
    let rows: Vec<Vec<String>> = items(&raw)
        .iter()
        .zip(settings)
        .map(|(f, settings)| {
            let primary = f
                .get("is_primary")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            vec![
                str_field(f, "id", "?").to_string(),
                str_field(f, "name", "?").to_string(),
                type_name(f),
                if primary {
                    "primary".into()
                } else {
                    short(&settings, SETTINGS_WIDTH)
                },
            ]
        })
        .collect();
    print_table(&["ID", "NAME", "TYPE", ""], &rows);
    Ok(())
}

pub(crate) async fn details(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    ids: &[String],
    with_doc: bool,
) -> Result<Vec<Value>> {
    let place = (ctx, ws, db);
    match (details_asked(place, ids, with_doc).await, ids) {
        (Err(alone_refused), [alone]) if alone_refused.asks_to_retry_later() => {
            let Some(another) = another_row(ctx, ws, db, alone).await else {
                return Err(alone_refused);
            };
            let mut rows = details_asked(place, &[alone.clone(), another], with_doc).await?;
            rows.retain(|row| str_field(row, "id", "") == alone);
            Ok(rows)
        }
        (rows, _) => rows,
    }
}

async fn details_asked(
    (ctx, ws, db): (&Ctx, &str, &str),
    ids: &[String],
    with_doc: bool,
) -> Result<Vec<Value>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    match ctx
        .client
        .get_database_row_details(ws, db, ids, Some(with_doc))
        .await?
    {
        Value::Array(rows) => Ok(rows),
        _ => Ok(Vec::new()),
    }
}

async fn another_row(ctx: &Ctx, ws: &str, db: &str, row: &str) -> Option<String> {
    let ids = all_row_ids(ctx, ws, db).await.ok()?;
    ids.into_iter().find(|id| id != row)
}

pub(crate) async fn all_row_ids(ctx: &Ctx, ws: &str, db: &str) -> Result<Vec<String>> {
    let data = ctx.client.get_database_row_ids(ws, db).await?;
    Ok(items(&data)
        .iter()
        .map(|r| str_field(r, "id", "").to_string())
        .filter(|id| !id.is_empty())
        .collect())
}

#[derive(Clone)]
struct GivenCell {
    arg: String,
    field: CellField,
    value: Value,
    two_way: Option<TwoWay>,
}

fn given_cells(fields: &[CellField], args: &CellArgs) -> Result<Vec<GivenCell>> {
    args.cell
        .iter()
        .map(|arg| {
            let (key, raw) = parse_cell_arg(arg)?;
            let field = collab_edit::field_for(fields, &key)?;
            let value = cell_value(field, &raw)?;
            Ok(GivenCell {
                arg: arg.clone(),
                field: field.clone(),
                value,
                two_way: None,
            })
        })
        .collect()
}

fn know_the_other_side(raw_fields: &Value, cells: &mut [GivenCell]) {
    for cell in cells {
        if cell.field.field_type == collab_edit::FIELD_TYPE_RELATION {
            cell.two_way = links::two_way_of(raw_fields, &cell.field.id);
        }
    }
}

fn is_select(field: &CellField) -> bool {
    matches!(
        field.field_type,
        collab_edit::FIELD_TYPE_SINGLE_SELECT | collab_edit::FIELD_TYPE_MULTI_SELECT
    )
}

fn gives_option_names(value: &Value, encoded: &Map<String, Value>) -> bool {
    let ids = str_field_of(encoded, "data");
    let names: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        one => vec![one],
    };
    names.iter().zip(ids.split(',')).all(|(name, id)| {
        name.as_str()
            .is_some_and(|name| name.is_empty() || name != id)
    })
}

fn str_field_of<'a>(entries: &'a Map<String, Value>, key: &str) -> &'a str {
    entries.get(key).and_then(Value::as_str).unwrap_or_default()
}

#[derive(Default)]
struct NewRowCells {
    by_name: Map<String, Value>,
    through_collab: Vec<GivenCell>,
}

fn changes_tasks_of_a_checklist(cell: &GivenCell) -> bool {
    cell.field.field_type == collab_edit::FIELD_TYPE_CHECKLIST
        && ["check", "uncheck", "remove"]
            .iter()
            .any(|change| cell.value.get(change).is_some())
}

fn server_finds_it_by_name(fields: &[CellField], field: &CellField) -> bool {
    fields
        .iter()
        .filter(|other| other.id != field.id)
        .all(|other| other.name != field.name && other.id != field.name)
}

fn new_row_cells(fields: &[CellField], args: &CellArgs) -> Result<NewRowCells> {
    row_cells(fields, args, None)
}

fn row_cells(fields: &[CellField], args: &CellArgs, row: Option<&Doc>) -> Result<NewRowCells> {
    let given = given_cells(fields, args)?;
    let mut cells = NewRowCells::default();
    for (index, cell) in given.iter().enumerate() {
        let current = row.and_then(|row| collab_edit::current_cell_data(row, &cell.field.id));
        let encoded = collab_edit::encode_cell(&cell.field, &cell.value, current.as_deref())
            .map_err(|e| {
                let hint = if is_select(&cell.field) {
                    " Add an option with `appf db field option add`."
                } else {
                    ""
                };
                Error::Validation(format!("{e}. Nothing was written.{hint}"))
            })?;
        let given_again = given
            .iter()
            .skip(index + 1)
            .any(|later| later.field.id == cell.field.id);
        if given_again {
            continue;
        }
        let server_stores_it_like_row_set = match cell.field.field_type {
            collab_edit::FIELD_TYPE_CHECKLIST
            | collab_edit::FIELD_TYPE_DATE_TIME
            | collab_edit::FIELD_TYPE_RELATION
            | collab_edit::FIELD_TYPE_PERSON
            | collab_edit::FIELD_TYPE_MEDIA
            | collab_edit::FIELD_TYPE_TIME => false,
            _ if is_select(&cell.field) => gives_option_names(&cell.value, &encoded),
            _ => true,
        };
        if server_stores_it_like_row_set && server_finds_it_by_name(fields, &cell.field) {
            cells
                .by_name
                .insert(cell.field.name.clone(), cell.value.clone());
        } else {
            cells.through_collab.push(cell.clone());
        }
    }
    Ok(cells)
}

struct RowTarget<'a> {
    ws: &'a str,
    db: &'a str,
    db_arg: &'a str,
    view: &'a str,
}

impl<'a> RowTarget<'a> {
    fn place(&self) -> InView<'a> {
        InView {
            ws: self.ws,
            db: self.db,
            view: self.view,
        }
    }
}

struct Written {
    updated: Vec<String>,
    bytes: usize,
    reminders: Vec<Value>,
}

enum Unwritten {
    Cells(Error),
    Reminders { error: Error, finish: Vec<String> },
}

impl From<Error> for Unwritten {
    fn from(error: Error) -> Self {
        Unwritten::Cells(error)
    }
}

fn cells_the_row_takes(
    row: &Doc,
    cells: &[GivenCell],
    asked: &[AskedReminder],
) -> Result<Vec<collab_edit::StagedCell>> {
    let mut staged = Vec::new();
    for cell in cells {
        let current = collab_edit::current_cell_data(row, &cell.field.id);
        let entries = collab_edit::encode_cell(&cell.field, &cell.value, current.as_deref())
            .map_err(Error::Validation)?;
        staged.push(collab_edit::StagedCell {
            field: cell.field.clone(),
            entries,
        });
    }
    for date in &date_reminders::date_reminders(row, &staged, asked) {
        if let Some(option) = date.asked {
            date_reminders::check_asked(&date.field, &date.after, option)?;
        }
    }
    Ok(staged)
}

async fn write_cells(
    ctx: &Ctx,
    target: &RowTarget<'_>,
    row_id: &str,
    cells: &[GivenCell],
    asked: &[AskedReminder],
) -> std::result::Result<Written, Unwritten> {
    let (ws, db) = (target.ws, target.db);
    let row = collab_edit::COLLAB_TYPE_DATABASE_ROW;
    let doc = collab_edit::fetch_collab_doc(&ctx.client, ws, row_id, row).await?;
    let before = row_json(&doc, row_id)?;
    let other_sides: Vec<_> = cells
        .iter()
        .filter_map(|cell| Some((cell.field.id.clone(), cell.two_way.clone()?)))
        .map(|side| {
            let old = links::linked_rows(&before, &side.0);
            (side, old)
        })
        .collect();
    let staged = cells_the_row_takes(&doc, cells, asked)?;
    let dates = date_reminders::date_reminders(&doc, &staged, asked);
    let yours = if dates.iter().any(DateReminder::needs_your_reminders) {
        Some(YourReminders::fetch(ctx, ws).await?)
    } else {
        None
    };
    let zone = local_zone();
    let planned = date_reminders::plan(&dates, yours.as_ref(), &zone);
    let view = if date_reminders::adds_a_reminder(&planned) {
        Some(date_reminders::view_for_reminders(ctx, ws, target.db_arg, db).await?)
    } else {
        None
    };
    let changed_first = date_reminders::changes_before_the_row(&planned);
    if let Some(yours) = &yours {
        date_reminders::write_before_the_row(ctx, ws, yours, &planned).await?;
    }
    let since = doc.transact().state_vector();
    let updated = if staged.is_empty() {
        Vec::new()
    } else {
        collab_edit::mutate_row_cells(&doc, db, &staged, row_id)?
    };
    let links = date_reminders::links_of(&planned);
    collab_edit::link_reminders(&doc, row_id, &links)?;
    let bytes = if staged.is_empty() && links.is_empty() {
        0
    } else {
        collab_edit::push_web_update(&ctx.client, ws, row_id, row, &doc, &since)
            .await
            .map_err(|e| {
                if changed_first {
                    Error::Other(format!(
                        "Your reminders were changed for the new cells, but row {row_id} was not written ({e}). \
                         Run the same command again."
                    ))
                } else {
                    e
                }
            })?
    };
    let after = row_json(&doc, row_id)?;
    for (two_way, old) in other_sides {
        let new = links::linked_rows(&after, &two_way.0);
        let this_side = TwoWay {
            database_id: db.to_string(),
            field_id: two_way.0,
        };
        links::change_other_side(ctx, ws, &this_side, &two_way.1, row_id, &old, &new).await?;
    }
    if let Some(yours) = &yours {
        date_reminders::write_after_the_row(ctx, ws, yours, &planned, row_id, view.as_deref())
            .await
            .map_err(|error| Unwritten::Reminders {
                error,
                finish: date_reminders::finishing_args(&planned, asked),
            })?;
    }
    Ok(Written {
        updated,
        bytes,
        reminders: date_reminders::report(&planned, &zone),
    })
}

pub(crate) fn shell_word(text: &str) -> String {
    let plain = |ch: char| ch.is_ascii_alphanumeric() || "-_./".contains(ch);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

fn row_set_command(
    ws: &str,
    db: &str,
    row_id: &str,
    cells: &[GivenCell],
    reminders: &[String],
) -> String {
    let mut command = format!(
        "appf db row set {} {}",
        shell_word(db),
        shell_word(&term_safe_line(row_id))
    );
    for cell in cells {
        command.push_str(&format!(" --cell {}", shell_word(&cell.arg)));
    }
    for reminder in reminders {
        command.push_str(&format!(" --reminder {}", shell_word(reminder)));
    }
    format!("{command} -w {}", shell_word(ws))
}

struct RemindersNotSet<'a> {
    ws: &'a str,
    db: &'a str,
    row_id: &'a str,
    made_by_add: bool,
}

impl RemindersNotSet<'_> {
    fn message(&self, error: &Error, finish: &[String]) -> String {
        let (done, warning) = if self.made_by_add {
            (
                "was created with its cells",
                " Do not run `appf db row add` again: it would create a second row.",
            )
        } else {
            ("and its cells were written", "")
        };
        format!(
            "Row {} {done}, but your reminders were not set ({error}).{warning} To set them, run:\n{}",
            term_safe_line(self.row_id),
            row_set_command(self.ws, self.db, self.row_id, &[], finish)
        )
    }
}

fn asked_args(asked: &[AskedReminder]) -> Vec<String> {
    asked.iter().map(|asked| asked.arg.clone()).collect()
}

fn field_names(cells: &[GivenCell]) -> String {
    let names: Vec<String> = cells
        .iter()
        .map(|cell| term_safe_line(&format!("{:?}", cell.field.name)))
        .collect();
    names.join(", ")
}

fn id_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn check_reminders_of_a_new_row(cells: &[GivenCell], asked: &[AskedReminder]) -> Result<()> {
    for reminder in asked {
        let given = cells
            .iter()
            .rev()
            .find(|cell| cell.field.id == reminder.field.id);
        let after = match given {
            Some(cell) => {
                let entries = collab_edit::encode_cell(&cell.field, &cell.value, None)
                    .map_err(Error::Validation)?;
                collab_edit::DateCell::default().after(&entries)
            }
            None => collab_edit::DateCell::default(),
        };
        date_reminders::check_asked(&reminder.field, &after, reminder.option)?;
    }
    Ok(())
}

fn is_empty_date(cell: &GivenCell) -> bool {
    cell.field.field_type == collab_edit::FIELD_TYPE_DATE_TIME
        && cell
            .value
            .as_str()
            .is_some_and(|text| text.trim().is_empty())
}

async fn row_add(
    ctx: &Ctx,
    target: &RowTarget<'_>,
    args: &CellArgs,
    reminders: &ReminderArgs,
    doc: Option<String>,
    spot: Option<Spot>,
) -> Result<()> {
    let (ws, db) = (target.ws, target.db);
    if let Some(spot) = &spot {
        row_actions::check_anchor(ctx, ws, db, spot).await?;
    }
    let (raw_fields, fields) = fetch_fields_of_view(ctx, &target.place()).await?;
    let linked = links::with_ids(ctx, ws, &raw_fields, &fields, args).await?;
    let asked = date_reminders::asked_reminders(&fields, reminders)?;
    let checked = |args: &CellArgs| {
        let mut cells = new_row_cells(&fields, args)?;
        know_the_other_side(&raw_fields, &mut cells.through_collab);
        cells.through_collab.retain(|cell| !is_empty_date(cell));
        check_reminders_of_a_new_row(&cells.through_collab, &asked)?;
        Ok::<_, Error>(cells)
    };
    checked(linked.before_upload())?;
    let body = read_row_body(ctx, doc.as_deref()).await?;
    let cells = checked(&linked.uploaded(ctx, ws, target.view).await?)?;
    let initialized = body.is_some();
    let by_name = Value::Object(cells.by_name);
    let answer = ctx
        .client
        .create_database_row(ws, db, Some(by_name), None)
        .await?;
    let id = id_text(&answer);
    let mut failed = Vec::new();
    if let Some(body) = body {
        if let Err(not_written) = appf_doc::ops::write_row_body(ctx, &id, body).await {
            failed.push(new_row_body_not_written(&id, not_written));
        }
    }
    let rest = cells.through_collab;
    let mut reminders_written = Vec::new();
    if !rest.is_empty() {
        match write_cells(ctx, target, &id, &rest, &asked).await {
            Ok(written) => reminders_written = written.reminders,
            Err(Unwritten::Reminders { error, finish }) => {
                let not_set = RemindersNotSet {
                    ws,
                    db,
                    row_id: &id,
                    made_by_add: true,
                };
                failed.push(not_set.message(&error, &finish));
            }
            Err(Unwritten::Cells(e)) => {
                failed.push(format!(
                    "Row {} was created, but these cells are not set: {} ({e}). \
                     Do not run `appf db row add` again: it would create a second row. To set the cells, run:\n{}",
                    term_safe_line(&id),
                    field_names(&rest),
                    row_set_command(ws, db, &id, &rest, &asked_args(&asked))
                ));
                return Err(Error::Other(failed.join("\n")));
            }
        }
    }
    let placed = match &spot {
        Some(spot) => match row_actions::place_new_row(ctx, ws, db, &id, spot).await {
            Ok(views) => Some(views),
            Err(e) => {
                failed.push(format!(
                    "Row {} was created at the end, but it was not moved next to row {}: {e}. \
                     Do not run `appf db row add` again: it would create a second row. \
                     Move it with `appf db row move`.",
                    term_safe_line(&id),
                    term_safe_line(spot.anchor())
                ));
                return Err(Error::Other(failed.join("\n")));
            }
        },
        None => None,
    };
    if !failed.is_empty() {
        return Err(Error::Other(failed.join("\n")));
    }
    if ctx.json {
        let mut answer = json!({"id": id, "document_initialized": initialized});
        if let Some(views) = &placed {
            answer["placed_in_views"] = json!(views);
        }
        if !reminders_written.is_empty() {
            answer["reminders"] = json!(reminders_written);
        }
        print_json(&answer);
    } else {
        println!("Created row {}", term_safe_line(&id));
        for line in date_reminders::report_lines(&reminders_written) {
            println!("{line}");
        }
    }
    Ok(())
}

async fn read_row_body<'c>(ctx: &'c Ctx, doc: Option<&str>) -> Result<Option<ReadText<'c>>> {
    match doc {
        Some(doc) => appf_doc::ops::read_row_body(ctx, doc).await,
        None => Ok(None),
    }
}

fn new_row_body_not_written(row_id: &str, failed: AppendFailed) -> String {
    let row = term_safe_line(row_id);
    let e = failed.error;
    let once = "Do not run `appf db row add` again: it would create a second row.";
    match failed.written {
        BodyWritten::Nothing => format!(
            "Row {row} was created, but its body is not written: {e}. {once} \
             Put the Markdown in a file and write the body with:\nappf doc append row:{row} --file <FILE>"
        ),
        BodyWritten::Part => format!(
            "Row {row} was created, but its body was written only in part: {e}. {once} \
             In that command, <PATH> is row:{row}."
        ),
        BodyWritten::All => format!("Row {row} was created and its body was written, but: {e}. {once}"),
    }
}

async fn replace_row_body(ctx: &Ctx, row_id: &str, body: ReadText<'_>) -> Result<()> {
    let path = format!("{}{row_id}", appf_doc::ops::ROW_PREFIX);
    let before = appf_doc::ops::blocks(ctx, &path).await?;
    let written = appf_doc::ops::write_row_body(ctx, row_id, body)
        .await
        .map_err(|failed| failed.error)?;
    let replaced = written
        .get("replaced_empty_paragraph")
        .and_then(Value::as_str);
    let old: Vec<String> = items(&before["blocks"])
        .iter()
        .filter_map(|block| block.get("id").and_then(Value::as_str))
        .filter(|id| Some(*id) != replaced)
        .map(str::to_string)
        .collect();
    if !old.is_empty() {
        appf_doc::ops::remove(ctx, &path, &old).await?;
    }
    Ok(())
}

#[derive(Debug, Default)]
struct ViewCheck {
    shown: usize,
    restored: usize,
    note: Option<String>,
}

async fn show_row_in_views(ctx: &Ctx, ws: &str, db: &str, row_id: &str) -> Result<ViewCheck> {
    let read = async {
        let doc =
            collab_edit::fetch_collab_doc(&ctx.client, ws, db, collab_edit::COLLAB_TYPE_DATABASE)
                .await?;
        let state = collab_edit::row_in_views(&doc, row_id, db)?;
        Ok::<_, Error>((doc, state))
    };
    let (doc, state) = match read.await {
        Ok(found) => found,
        Err(e) => {
            return Ok(ViewCheck {
                note: Some(format!(
                    "The row was written, but appf could not check that the views show it: {e}"
                )),
                ..ViewCheck::default()
            })
        }
    };
    if state.hidden == 0 {
        let note = (state.shown == 0).then(|| {
            format!("Row {row_id} is in no view of database {db}, so the web app does not show it.")
        });
        return Ok(ViewCheck {
            shown: state.shown,
            restored: 0,
            note,
        });
    }
    let since = doc.transact().state_vector();
    let restored = collab_edit::set_collab_row_deleted(&doc, row_id, false, db)?;
    collab_edit::push_web_update(&ctx.client, ws, db, collab_edit::COLLAB_TYPE_DATABASE, &doc, &since)
        .await
        .map_err(|e| {
            Error::Other(format!(
                "Row {row_id} was written, but it was deleted earlier and is still hidden in the views: {e}"
            ))
        })?;
    Ok(ViewCheck {
        shown: state.shown + restored,
        restored,
        note: None,
    })
}

async fn row_exists(ctx: &Ctx, ws: &str, db: &str, id: &str) -> Result<bool> {
    let found = details(ctx, ws, db, &[id.to_string()], false).await?;
    Ok(found.iter().any(|row| str_field(row, "id", "") == id))
}

async fn old_style_row_exists(ctx: &Ctx, ws: &str, db: &str, target: &UpsertKey) -> bool {
    target.salt != 0
        && row_exists(ctx, ws, db, &target.plain_row_id.to_string())
            .await
            .unwrap_or(false)
}

async fn upsert_cells(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    row_id: &str,
    fields: &[CellField],
    args: &CellArgs,
) -> Result<NewRowCells> {
    let for_a_new_row = new_row_cells(fields, args);
    let needs_the_row = for_a_new_row.is_err()
        && given_cells(fields, args)?
            .iter()
            .any(changes_tasks_of_a_checklist);
    if !needs_the_row || !row_exists(ctx, ws, db, row_id).await? {
        return for_a_new_row;
    }
    let row_type = collab_edit::COLLAB_TYPE_DATABASE_ROW;
    let row = collab_edit::fetch_collab_doc(&ctx.client, ws, row_id, row_type).await?;
    row_cells(fields, args, Some(&row))
}

fn raw_key_note(row_id: &str) -> Option<String> {
    let id = Uuid::parse_str(row_id).ok()?;
    (!upsert_key::shown_by_the_web_app(&id)).then(|| {
        "The web app may not show this row. Leave out --raw-key so that appf picks a key form that shows; \
         that addresses a different row."
            .to_string()
    })
}

async fn row_upsert(
    ctx: &Ctx,
    place: &InView<'_>,
    key: &str,
    raw: bool,
    args: &CellArgs,
    doc: Option<String>,
) -> Result<()> {
    let (ws, db) = (place.ws, place.db);
    let target = if raw {
        if key.is_empty() {
            return Err(Error::Validation(upsert_key::EMPTY_KEY.into()));
        }
        None
    } else {
        Some(upsert_key::web_safe_key(ws, db, key)?)
    };
    let pre_hash = target.as_ref().map_or(key, |t| t.pre_hash.as_str());
    let (raw_fields, fields) = fetch_fields_of_view(ctx, place).await?;
    let row_id = match &target {
        Some(target) => target.row_id,
        None => upsert_key::raw_key_row_id(ws, db, key)?,
    };
    let linked = links::with_ids(ctx, ws, &raw_fields, &fields, args).await?;
    let row = row_id.to_string();
    upsert_cells(ctx, ws, db, &row, &fields, linked.before_upload()).await?;
    let body = read_row_body(ctx, doc.as_deref()).await?;
    let args = &linked.uploaded(ctx, ws, place.view).await?;
    let mut cells = upsert_cells(ctx, ws, db, &row, &fields, args).await?;
    know_the_other_side(&raw_fields, &mut cells.through_collab);
    let initialized = body.is_some();
    let by_name = Value::Object(cells.by_name);
    let answer = ctx
        .client
        .upsert_database_row(ws, db, pre_hash, Some(by_name), None)
        .await?;
    let id = id_text(&answer);
    let body_unset = match body {
        Some(body) => replace_row_body(ctx, &id, body).await.err().map(|e| {
            format!(
                "Row {} was written, but its body was not replaced: {e}. \
                 Run the same command again, which replaces the body of the same row.",
                term_safe_line(&id)
            )
        }),
        None => None,
    };
    let rest = cells.through_collab;
    let unset = if rest.is_empty() {
        None
    } else {
        let target = RowTarget {
            ws,
            db,
            db_arg: db,
            view: place.view,
        };
        write_cells(ctx, &target, &id, &rest, &[]).await.err()
    };
    let unset = unset.map(|unwritten| match unwritten {
        Unwritten::Cells(e) => (e, true),
        Unwritten::Reminders { error, finish } => {
            let not_set = RemindersNotSet {
                ws,
                db,
                row_id: &id,
                made_by_add: false,
            };
            (Error::Other(not_set.message(&error, &finish)), false)
        }
    });
    let mut notes = Vec::new();
    if raw {
        notes.extend(raw_key_note(&id));
    }
    if let Some(target) = &target {
        let expected = target.row_id.to_string();
        if id != expected {
            notes.push(format!(
                "The server answered with row id {}, not {expected} as appf worked out; the web app may not show this row.",
                term_safe_line(&id)
            ));
        }
        if old_style_row_exists(ctx, ws, db, target).await {
            notes.push(format!(
                "An older row for this key exists as {old}. The web app does not show it, and this command did not change it. \
                 To remove it: appf db row rm {db} {old} --yes",
                old = target.plain_row_id
            ));
        }
    }
    let check = show_row_in_views(ctx, ws, db, &id).await;
    let body_unset = body_unset.map(|e| format!("{e}\n")).unwrap_or_default();
    if let Some((e, cells_unset)) = unset {
        let hidden = check.err().map(|e| format!("{e}\n")).unwrap_or_default();
        let hidden = format!("{hidden}{body_unset}");
        if !cells_unset {
            return Err(Error::Other(format!("{hidden}{e}")));
        }
        return Err(Error::Other(format!(
            "{hidden}Row {} was written, but these cells are not set: {} ({e}). \
             Run the same command again, which writes to the same row, or set the cells with:\n{}",
            term_safe_line(&id),
            field_names(&rest),
            row_set_command(ws, db, &id, &rest, &[])
        )));
    }
    let check = check?;
    if !body_unset.is_empty() {
        return Err(Error::Other(body_unset.trim_end().to_string()));
    }
    notes.extend(check.note.clone());
    if ctx.json {
        print_json(&json!({
            "id": id,
            "document_initialized": initialized,
            "pre_hash": pre_hash,
            "views_showing": check.shown,
            "views_restored": check.restored,
            "notes": notes,
        }));
    } else {
        println!("Upserted row {}", term_safe_line(&id));
        if check.restored > 0 {
            println!(
                "The row was deleted earlier; it is shown again in {} view(s).",
                check.restored
            );
        }
        print_notes(&notes);
    }
    Ok(())
}

async fn row_set(
    ctx: &Ctx,
    target: &RowTarget<'_>,
    row_id: &str,
    args: &CellArgs,
    reminders: &ReminderArgs,
) -> Result<()> {
    let (ws, db) = (target.ws, target.db);
    if args.cell.is_empty() && reminders.reminder.is_empty() {
        return Err(Error::Validation(
            "No cells given. Use --cell 'Field name=value' or --reminder 'Field name=oneDayBefore'."
                .into(),
        ));
    }
    let ids = [row_id.to_string()];
    let place = target.place();
    let (found, fields) = tokio::join!(
        details(ctx, ws, db, &ids, false),
        fetch_fields_of_view(ctx, &place)
    );
    if found?.is_empty() {
        return Err(Error::Other(format!(
            "Row {row_id} was not found in database {db}."
        )));
    }
    let (raw_fields, fields) = fields?;
    if fields.is_empty() {
        return Err(Error::Other(format!("Database {db} has no fields.")));
    }
    let asked = date_reminders::asked_reminders(&fields, reminders)?;
    let linked = links::with_ids(ctx, ws, &raw_fields, &fields, args).await?;
    let before_upload = given_cells(&fields, linked.before_upload())?;
    if linked.uploads_a_file() {
        let row = collab_edit::COLLAB_TYPE_DATABASE_ROW;
        let row = collab_edit::fetch_collab_doc(&ctx.client, ws, row_id, row).await?;
        cells_the_row_takes(&row, &before_upload, &asked)?;
    }
    let args = &linked.uploaded(ctx, ws, target.view).await?;
    let mut cells = given_cells(&fields, args)?;
    know_the_other_side(&raw_fields, &mut cells);
    let written = match write_cells(ctx, target, row_id, &cells, &asked).await {
        Ok(written) => written,
        Err(Unwritten::Cells(e)) => return Err(e),
        Err(Unwritten::Reminders { error, finish }) => {
            let not_set = RemindersNotSet {
                ws,
                db,
                row_id,
                made_by_add: false,
            };
            return Err(Error::Other(not_set.message(&error, &finish)));
        }
    };
    if ctx.json {
        print_json(&json!({
            "row_id": row_id,
            "updated": written.updated,
            "update_bytes": written.bytes,
            "reminders": written.reminders,
        }));
    } else {
        println!("Updated row {row_id} ({} cell(s))", cells.len());
        for line in date_reminders::report_lines(&written.reminders) {
            println!("{line}");
        }
    }
    Ok(())
}

pub(crate) fn primary_name(raw_fields: &Value) -> Option<&str> {
    items(raw_fields)
        .iter()
        .find(|f| f.get("is_primary").and_then(Value::as_bool) == Some(true))
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str)
}

const OTHER_CELLS_SHOWN: usize = 3;

fn is_unticked_checkbox(field: &Value, cell: &Value) -> bool {
    field.get("field_type_id").and_then(Value::as_i64) == Some(collab_edit::FIELD_TYPE_CHECKBOX)
        && matches!(
            display_cell(cell).to_lowercase().as_str(),
            "false" | "no" | "0"
        )
}

fn other_filled_cells(raw_fields: &Value, cells: &Value, primary: Option<&str>) -> String {
    let shown: Vec<String> = items(raw_fields)
        .iter()
        .filter_map(|field| Some((field, field.get("name").and_then(Value::as_str)?)))
        .filter(|(_, name)| Some(*name) != primary)
        .filter_map(|(field, name)| {
            let cell = cells.get(name)?;
            (!is_unticked_checkbox(field, cell))
                .then(|| (name, short(&display_cell(cell), CELL_WIDTH)))
        })
        .filter(|(_, text)| !text.trim().is_empty())
        .take(OTHER_CELLS_SHOWN)
        .map(|(name, text)| format!("{name}: {text}"))
        .collect();
    shown.join("; ")
}

async fn row_rm(ctx: &Ctx, ws: &str, db: &str, row_ids: &[String], yes: bool) -> Result<()> {
    let found = details(ctx, ws, db, row_ids, false).await?;
    for id in row_ids {
        if !found.iter().any(|r| str_field(r, "id", "") == id) {
            return Err(Error::Other(format!(
                "Row {id} was not found in database {db}. Nothing was deleted."
            )));
        }
    }
    if !yes {
        let (raw_fields, _) = fetch_fields(ctx, ws, db).await?;
        let primary = primary_name(&raw_fields);
        let table: Vec<Vec<String>> = row_ids
            .iter()
            .map(|id| {
                let cells = found
                    .iter()
                    .find(|r| str_field(r, "id", "") == id)
                    .and_then(|r| r.get("cells"))
                    .unwrap_or(&Value::Null);
                let title = primary
                    .and_then(|name| cells.get(name))
                    .map(|cell| short(&display_cell(cell), CELL_WIDTH))
                    .unwrap_or_default();
                vec![
                    id.clone(),
                    title,
                    other_filled_cells(&raw_fields, cells, primary),
                ]
            })
            .collect();
        if ctx.json {
            let rows: Vec<Value> = table
                .iter()
                .map(|line| {
                    json!({"row_id": line.first(), "primary_cell": line.get(1), "other_cells": line.get(2)})
                })
                .collect();
            print_json(&json!({"would_delete": rows, "database_id": db}));
        } else {
            println!("Would delete {} row(s) of database {db}:", row_ids.len());
            print_table(
                &["ROW", primary.unwrap_or("PRIMARY CELL"), "OTHER CELLS"],
                &table,
            );
        }
        return Err(Error::Validation(
            "Nothing was deleted. Run it again with --yes to delete these rows.".into(),
        ));
    }
    let doc = collab_edit::fetch_collab_doc(&ctx.client, ws, db, collab_edit::COLLAB_TYPE_DATABASE)
        .await?;
    let since = doc.transact().state_vector();
    let mut done = Vec::new();
    for id in row_ids {
        let views = collab_edit::set_collab_row_deleted(&doc, id, true, db)?;
        done.push(json!({"row_id": id, "views": views}));
    }
    let bytes = collab_edit::push_web_update(
        &ctx.client,
        ws,
        db,
        collab_edit::COLLAB_TYPE_DATABASE,
        &doc,
        &since,
    )
    .await?;
    if ctx.json {
        print_json(&json!({"deleted": done, "update_bytes": bytes}));
    } else {
        println!("Deleted {} row(s)", row_ids.len());
    }
    Ok(())
}

async fn field_add(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    name: &str,
    field_type: &str,
    setup: &SetupArgs,
    two_way: &TwoWayArgs,
) -> Result<String> {
    if name.trim().is_empty() {
        return Err(Error::Validation(
            "The field name must not be empty.".into(),
        ));
    }
    let type_id = field_type_id(field_type)?;
    if two_way.two_way && type_id != collab_edit::FIELD_TYPE_RELATION {
        return Err(Error::Validation(format!(
            "--two-way is for a relation field, not for a {} field. Nothing was changed.",
            field_type_name(type_id)
        )));
    }
    if !fields::is_made_by_the_server(type_id, setup) {
        return fields::add(ctx, ws, db, name, type_id, setup, two_way).await;
    }
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/database/{db}/fields"),
            Some(json!({"name": name, "field_type": type_id})),
        )
        .await?;
    if ctx.json {
        print_json(&data);
    } else {
        println!("{}", fields::added_line(name, type_id, &id_text(&data)));
    }
    Ok(id_text(&data))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FieldPick {
    id: String,
    name: String,
    type_name: String,
    primary: bool,
}

fn pick_field(raw_fields: &Value, token: &str) -> Result<FieldPick> {
    let all: Vec<FieldPick> = items(raw_fields)
        .iter()
        .filter_map(|f| {
            Some(FieldPick {
                id: f.get("id").and_then(Value::as_str)?.to_string(),
                name: str_field(f, "name", "").to_string(),
                type_name: type_name(f),
                primary: f
                    .get("is_primary")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect();
    if let Some(by_id) = all.iter().find(|f| f.id == token) {
        return Ok(by_id.clone());
    }
    let wanted = token.trim().to_lowercase();
    let by_name: Vec<&FieldPick> = all
        .iter()
        .filter(|f| f.name.trim().to_lowercase() == wanted)
        .collect();
    match by_name.as_slice() {
        [one] => Ok((*one).clone()),
        [] => {
            let names: Vec<String> = all.iter().map(|f| format!("{:?}", f.name)).collect();
            Err(Error::Validation(format!(
                "No field {token:?} (fields: {}).",
                names.join(", ")
            )))
        }
        many => {
            let ids: Vec<String> = many.iter().map(|f| format!("{:?}", f.id)).collect();
            Err(Error::Validation(format!(
                "{} fields are named {token:?}. Give the field id instead: {}.",
                many.len(),
                ids.join(", ")
            )))
        }
    }
}

const CHOOSE_GROUP_BY: &str = "choose another \"Group by\" field for that board in the app";

fn grouping_left(groups: usize) -> Option<String> {
    (groups > 0).then(|| {
        format!(
            "{groups} grouping(s) of a board still name this field; the web app leaves them too. \
             To fix that, {CHOOSE_GROUP_BY}."
        )
    })
}

fn kept_by_field_rm(groups: usize) -> Vec<String> {
    let cells = "The cells of this field would stay in the stored rows, but no longer show.";
    let grouping = (groups > 0).then(|| {
        format!(
            "{groups} grouping(s) of a board would still name this field. After deleting, {CHOOSE_GROUP_BY}."
        )
    });
    std::iter::once(cells.to_string()).chain(grouping).collect()
}

fn print_notes(notes: &[String]) {
    for note in notes {
        eprintln!("note: {note}");
    }
}

async fn fields_of_view_and_database<'a>(
    ctx: &'a Ctx,
    place: &InView<'a>,
) -> Result<(Value, Result<crate::open::OpenDatabase<'a>>)> {
    let (ws, db) = (place.ws, place.db);
    let (fields, open) = tokio::join!(
        fetch_fields(ctx, ws, db),
        crate::open::OpenDatabase::open(ctx, ws, db),
    );
    let (raw_fields, _) = fields?;
    let raw_fields = match &open {
        Ok(open) => {
            let order = crate::columns::fields_in_view_order(open, place.view).await;
            in_order(raw_fields, &rows::ids_of(&order))
        }
        Err(_) => raw_fields,
    };
    Ok((raw_fields, open))
}

async fn field_rm(ctx: &Ctx, place: &InView<'_>, token: &str, yes: bool) -> Result<()> {
    let (ws, db) = (place.ws, place.db);
    let (raw_fields, open) = fields_of_view_and_database(ctx, place).await?;
    let field = pick_field(&raw_fields, token)?;
    if field.primary {
        return Err(Error::Validation(format!(
            "Field {:?} is the primary field of database {db} and cannot be deleted.",
            field.name
        )));
    }
    let doc = open?.doc;
    let since = doc.transact().state_vector();
    let removal = collab_edit::delete_database_field(&doc, db, &field.id)?;
    let summary = json!({
        "field_id": field.id,
        "name": field.name,
        "field_type": field.type_name,
        "database_id": db,
        "views": removal.views,
        "field_orders": removal.field_orders,
        "field_settings": removal.field_settings,
        "filters": removal.filters,
        "sorts": removal.sorts,
        "groups_left": removal.groups_left,
    });
    let parts = format!(
        "{} view(s): {} place(s) in the field order, {} field setting(s), {} filter(s), {} sort(s)",
        removal.views, removal.field_orders, removal.field_settings, removal.filters, removal.sorts
    );
    let label = format!(
        "field {} ({}, {})",
        term_safe_line(&format!("{:?}", field.name)),
        term_safe_line(&field.id),
        term_safe_line(&field.type_name)
    );
    if !yes {
        let notes = kept_by_field_rm(removal.groups_left);
        if ctx.json {
            print_json(&json!({"would_delete": summary, "notes": notes}));
        } else {
            println!("Would delete {label} of database {db} for good.");
            println!("It would go from {parts}.");
            print_notes(&notes);
        }
        return Err(Error::Validation(
            "Nothing was deleted. Run it again with --yes to delete this field for good.".into(),
        ));
    }
    let bytes = collab_edit::push_web_update(
        &ctx.client,
        ws,
        db,
        collab_edit::COLLAB_TYPE_DATABASE,
        &doc,
        &since,
    )
    .await?;
    let notes: Vec<String> = grouping_left(removal.groups_left).into_iter().collect();
    if ctx.json {
        print_json(&json!({"deleted": summary, "update_bytes": bytes, "notes": notes}));
    } else {
        println!("Deleted {label}");
        println!("Removed from {parts}.");
        print_notes(&notes);
    }
    Ok(())
}

async fn field_rename(ctx: &Ctx, place: &InView<'_>, token: &str, new_name: &str) -> Result<()> {
    let (ws, db) = (place.ws, place.db);
    let new_name = new_name.trim();
    if new_name.is_empty() {
        return Err(Error::Validation(
            "The new field name must not be empty.".into(),
        ));
    }
    let (raw_fields, open) = fields_of_view_and_database(ctx, place).await?;
    let field = pick_field(&raw_fields, token)?;
    let holder = items(&raw_fields).iter().find(|f| {
        str_field(f, "id", "") != field.id
            && str_field(f, "name", "").trim().to_lowercase() == new_name.to_lowercase()
    });
    if let Some(holder) = holder {
        return Err(Error::Validation(format!(
            "Another field of database {db} is already named {new_name:?}: {} (field id {}). \
             Nothing was changed. Give another name, or rename that field first.",
            term_safe_line(&format!("{:?}", str_field(holder, "name", ""))),
            term_safe_line(str_field(holder, "id", "?"))
        )));
    }
    let changed = field.name != new_name;
    let mut bytes = 0;
    if changed {
        let doc = open?.doc;
        let since = doc.transact().state_vector();
        collab_edit::rename_database_field(&doc, db, &field.id, new_name)?;
        bytes = collab_edit::push_web_update(
            &ctx.client,
            ws,
            db,
            collab_edit::COLLAB_TYPE_DATABASE,
            &doc,
            &since,
        )
        .await?;
    }
    if ctx.json {
        print_json(&json!({
            "field_id": field.id,
            "old_name": field.name,
            "name": new_name,
            "changed": changed,
            "update_bytes": bytes,
        }));
    } else if changed {
        println!(
            "Renamed field {} to {new_name:?} ({})",
            term_safe_line(&format!("{:?}", field.name)),
            term_safe_line(&field.id)
        );
    } else {
        println!(
            "Field {} already has the name {new_name:?}.",
            term_safe_line(&field.id)
        );
    }
    Ok(())
}

async fn option_add(ctx: &Ctx, place: &InView<'_>, token: &str, names: &[String]) -> Result<()> {
    let (ws, db) = (place.ws, place.db);
    let (raw_fields, open) = fields_of_view_and_database(ctx, place).await?;
    let field = pick_field(&raw_fields, token)?;
    let doc = open?.doc;
    let since = doc.transact().state_vector();
    let outcome = collab_edit::add_select_options(&doc, db, &field.id, names)?;
    let mut bytes = 0;
    if !outcome.added.is_empty() {
        bytes = collab_edit::push_web_update(
            &ctx.client,
            ws,
            db,
            collab_edit::COLLAB_TYPE_DATABASE,
            &doc,
            &since,
        )
        .await?;
    }
    if ctx.json {
        let added: Vec<Value> = outcome
            .added
            .iter()
            .map(|opt| json!({"id": opt.id, "name": opt.name, "color": opt.color}))
            .collect();
        print_json(&json!({
            "field_id": field.id,
            "added": added,
            "existing": outcome.existing,
            "board_columns": outcome.board_columns,
            "update_bytes": bytes,
        }));
        return Ok(());
    }
    let label = term_safe_line(&format!("{:?}", field.name)).to_string();
    for opt in &outcome.added {
        println!(
            "Added option {} ({}, {}) to field {label}",
            term_safe_line(&format!("{:?}", opt.name)),
            opt.id,
            opt.color
        );
    }
    for name in &outcome.existing {
        println!(
            "Field {label} already has the option {}.",
            term_safe_line(&format!("{name:?}"))
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_types_by_word_and_number() {
        assert_eq!(field_type_id("Multiselect").unwrap(), 4);
        assert_eq!(field_type_id("7").unwrap(), 7);
        assert_eq!(field_type_id("created-time").unwrap(), 9);
        assert!(field_type_id("20").is_err());
        assert!(field_type_id("blob").is_err());
    }

    fn text_field(id: &str, name: &str) -> CellField {
        CellField {
            id: id.into(),
            name: name.into(),
            field_type: collab_edit::FIELD_TYPE_RICH_TEXT,
            content: Value::Null,
        }
    }

    fn cells_of(given: &[&str]) -> CellArgs {
        CellArgs {
            cell: given.iter().map(|cell| cell.to_string()).collect(),
        }
    }

    fn written_to(cells: &NewRowCells, fields: &[CellField]) -> Vec<(String, Value)> {
        let by_name = cells.by_name.iter().map(|(name, value)| {
            let field = fields.iter().find(|field| &field.name == name).unwrap();
            (field.id.clone(), value.clone())
        });
        let through_collab = cells
            .through_collab
            .iter()
            .map(|cell| (cell.field.id.clone(), cell.value.clone()));
        let mut written: Vec<_> = by_name.chain(through_collab).collect();
        written.sort_by(|a, b| a.0.cmp(&b.0));
        written
    }

    #[test]
    fn a_new_row_writes_each_cell_given_by_field_id_to_that_field_when_two_fields_share_a_name() {
        let fields = [
            text_field("first1", "Description"),
            text_field("second", "Description"),
            text_field("other1", "Notes"),
        ];
        for given in [
            ["first1=Title", "second=Body"],
            ["second=Body", "first1=Title"],
            ["Description=Title", "second=Body"],
        ] {
            let cells = new_row_cells(&fields, &cells_of(&given)).unwrap();
            assert_eq!(
                written_to(&cells, &fields),
                vec![
                    ("first1".to_string(), json!("Title")),
                    ("second".to_string(), json!("Body")),
                ],
                "{given:?}"
            );
        }
    }

    #[test]
    fn a_new_row_sends_a_cell_by_name_only_when_no_other_field_answers_to_that_name() {
        let fields = [
            text_field("first1", "Description"),
            text_field("second", "Description"),
            text_field("other1", "Notes"),
            text_field("Notes2", "Extra"),
            text_field("third1", "Notes2"),
        ];
        let given = ["first1=a", "second=b", "Notes=c", "Notes2=d", "third1=e"];
        let cells = new_row_cells(&fields, &cells_of(&given)).unwrap();
        let mut by_name: Vec<&String> = cells.by_name.keys().collect();
        by_name.sort();
        assert_eq!(by_name, vec!["Extra", "Notes"]);
    }

    #[test]
    fn a_cell_given_by_a_name_two_fields_share_goes_to_the_first_of_them_in_the_order_of_the_view()
    {
        let field = |id: &str, name: &str| json!({"id": id, "name": name, "field_type_id": 0});
        let as_the_server_sends_them = json!([
            field("second", "Description"),
            field("other1", "Notes"),
            field("first1", "Description"),
        ]);
        let order = ["first1", "second", "other1"].map(str::to_string);
        let (_, fields) = with_cell_fields(in_order(as_the_server_sends_them, &order));
        for given in [
            ["Description=Title", "second=Body"],
            ["second=Body", "Description=Title"],
        ] {
            let cells = new_row_cells(&fields, &cells_of(&given)).unwrap();
            assert_eq!(
                written_to(&cells, &fields),
                vec![
                    ("first1".to_string(), json!("Title")),
                    ("second".to_string(), json!("Body")),
                ],
                "{given:?}"
            );
        }
        let named: Vec<&str> = fields.iter().map(|field| field.id.as_str()).collect();
        assert_eq!(named, ["first1", "second", "other1"]);
    }

    #[test]
    fn fields_whose_view_cannot_be_read_are_used_as_the_server_sends_them_unless_two_share_a_name()
    {
        let field = |id: &str, name: &str| json!({"id": id, "name": name});
        let unreadable = || Err(Error::Other("no view today".into()));
        let plain = json!([field("b", "Notes"), field("a", "Name")]);
        assert_eq!(
            in_the_order_of_the_view(plain.clone(), unreadable()).unwrap(),
            plain
        );
        let shared = json!([field("b", "Name "), field("a", "Name")]);
        let refused = in_the_order_of_the_view(shared, unreadable()).unwrap_err();
        assert!(refused.to_string().contains("no view today"), "{refused}");
    }

    #[test]
    fn a_cell_key_that_is_a_field_id_names_that_field_before_a_field_of_that_name() {
        let fields = [text_field("first1", "second"), text_field("second", "Body")];
        let field = collab_edit::field_for(&fields, "second").unwrap();
        assert_eq!(field.id, "second");
        let field = collab_edit::field_for(&fields, "Body").unwrap();
        assert_eq!(field.id, "second");
    }
}
