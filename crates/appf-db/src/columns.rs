use appf_core::collab_edit::{FIELD_TYPE_CHECKBOX, FIELD_TYPE_CHECKLIST, FIELD_TYPE_FORMULA};
use appf_core::collab_fields::{
    place_field, set_calculation, set_field_setting, setting_number, DatabaseField, DatabaseView,
    DEFAULT_WIDTH, HIDDEN,
};
use appf_core::collab_rows::Spot;
use appf_core::collab_view_settings::{number, LAYOUT_GRID};
use appf_core::output::{print_json, print_table, term_safe_line};
use appf_core::{Ctx, Error, Result};
use appf_formula::Kind;
use clap::{ArgGroup, Args, ValueEnum};
use serde_json::{json, Value};
use yrs::Any;

use crate::book::{result_kind, Answer, Meaning};
use crate::cmds::resolve_database;
use crate::kinds::field_type_name;
use crate::open::OpenDatabase;
use crate::rollup::{roll_up, Calculation};
use crate::rows::rows_of_view;
use crate::values::{number_in, text_in};

pub const MIN_WIDTH: u32 = 50;
const COUNT: i64 = 5;
const EMPTY: i64 = 6;
const FILLED: i64 = 7;
const NONE: &str = "none";
const BREAK_THE_WEB_APP: [i64; 4] = [0, 1, 2, 3];

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("place").required(true).args(["before", "after"])))]
pub struct FieldSpot {
    #[arg(
        long,
        value_name = "FIELD",
        allow_hyphen_values = true,
        help = "Put the field just left of this field"
    )]
    pub before: Option<String>,
    #[arg(
        long,
        value_name = "FIELD",
        allow_hyphen_values = true,
        help = "Put the field just right of this field"
    )]
    pub after: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Plain,
    Number,
    Checkbox,
    Checklist,
}

fn column_of(fields: &[DatabaseField], field: &DatabaseField) -> Column {
    match field.field_type {
        1 => Column::Number,
        FIELD_TYPE_FORMULA if result_kind(fields, &field.id) == Some(Kind::Number) => {
            Column::Number
        }
        FIELD_TYPE_CHECKBOX => Column::Checkbox,
        FIELD_TYPE_CHECKLIST => Column::Checklist,
        _ => Column::Plain,
    }
}

fn offered(column: Column) -> &'static [(i64, &'static str)] {
    match column {
        Column::Plain => &[
            (COUNT, "count"),
            (EMPTY, "count-empty"),
            (FILLED, "count-filled"),
        ],
        Column::Number => &[
            (COUNT, "count"),
            (EMPTY, "count-empty"),
            (FILLED, "count-filled"),
            (4, "sum"),
            (0, "average"),
            (3, "min"),
            (1, "max"),
            (2, "median"),
        ],
        Column::Checkbox => &[
            (COUNT, "count"),
            (EMPTY, "count-unchecked"),
            (FILLED, "count-checked"),
        ],
        Column::Checklist => &[
            (COUNT, "count"),
            (EMPTY, "count-uncompleted"),
            (FILLED, "count-completed"),
        ],
    }
}

fn calculation_name(column: Column, kind: i64) -> String {
    offered(column)
        .iter()
        .chain(offered(Column::Number))
        .find(|(known, _)| *known == kind)
        .map_or_else(|| format!("type {kind}"), |(_, name)| (*name).to_string())
}

fn calculation_in(column: Column, field: &DatabaseField, text: &str) -> Result<Option<i64>> {
    let wanted = text.trim().to_lowercase().replace(['_', ' '], "-");
    if wanted == NONE {
        return Ok(None);
    }
    if let Some((kind, _)) = offered(column).iter().find(|(_, name)| *name == wanted) {
        return Ok(Some(*kind));
    }
    let names: Vec<&str> = offered(column).iter().map(|(_, name)| *name).collect();
    Err(Error::Validation(format!(
        "The foot of {} does not calculate {}. It can: {}, or {NONE}.",
        quoted(&field.name),
        quoted(text),
        names.join(", ")
    )))
}

fn is_filled(column: Column, answer: &Answer) -> bool {
    match column {
        Column::Checkbox => answer.meaning == Meaning::Check(true),
        Column::Checklist => answer.meaning == Meaning::Tasks(1.0),
        Column::Plain | Column::Number => !answer.text.trim().is_empty(),
    }
}

fn worked_out(
    column: Column,
    kind: i64,
    field: &DatabaseField,
    answers: &[Answer],
) -> (String, Any) {
    let counted = |amount: usize| (amount.to_string(), number(amount as i64));
    let filled = answers
        .iter()
        .filter(|answer| is_filled(column, answer))
        .count();
    match kind {
        COUNT => counted(answers.len()),
        EMPTY => counted(answers.len() - filled),
        FILLED => counted(filled),
        _ => {
            let calculation = Calculation {
                id: kind,
                show_as: 0,
                counted_options: Vec::new(),
            };
            let answer = roll_up(&calculation, Some(field), answers.len(), answers, &|_| {
                String::new()
            });
            let stored = match answer.meaning {
                Meaning::Number(value) => (value + 0.0).to_string(),
                _ => String::new(),
            };
            (answer.text, Any::from(stored))
        }
    }
}

fn quoted(text: &str) -> String {
    term_safe_line(&format!("{text:?}"))
}

async fn open_view<'a>(
    ctx: &'a Ctx,
    ws: &'a str,
    arg: &str,
) -> Result<(OpenDatabase<'a>, DatabaseView)> {
    let db = resolve_database(ctx, ws, arg).await?;
    let mut open = OpenDatabase::open(ctx, ws, &db).await?;
    let view = open.view_named(arg).await?.clone();
    open.fields = in_view_order(&open.fields, &view)
        .into_iter()
        .cloned()
        .collect();
    Ok((open, view))
}

fn need_a_grid(view: &DatabaseView) -> Result<()> {
    if view.layout == LAYOUT_GRID {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "View {} is not a grid. Only a grid has calculations at its foot.",
        quoted(&view.name)
    )))
}

async fn answers_of(
    open: &OpenDatabase<'_>,
    view: &DatabaseView,
    field_ids: &[String],
) -> Result<Vec<(String, Vec<Answer>)>> {
    let (rows, book) = rows_of_view(open.ctx, open.ws, &open.id, &view.id, field_ids).await?;
    Ok(field_ids
        .iter()
        .map(|field| {
            let answers = match &book {
                Some(book) => rows
                    .iter()
                    .map(|row| book.answer(&open.id, row, field))
                    .collect(),
                None => Vec::new(),
            };
            (field.clone(), answers)
        })
        .collect())
}

pub async fn calc(ctx: &Ctx, ws: &str, arg: &str, token: &str, text: &str) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    need_a_grid(&view)?;
    let field = open.field(token)?.clone();
    let column = column_of(&open.fields, &field);
    let kind = calculation_in(column, &field, text)?;
    let (shown, stored) = match kind {
        Some(kind) => {
            let ids = [field.id.clone()];
            let answers = answers_of(&open, &view, &ids).await?;
            let answers = answers
                .first()
                .map(|(_, all)| all.as_slice())
                .unwrap_or(&[]);
            let (shown, stored) = worked_out(column, kind, &field, answers);
            (Some(shown), Some((kind, stored)))
        }
        None => (None, None),
    };
    set_calculation(&open.doc, &open.id, &view.id, &field.id, stored)?;
    let bytes = open.save().await?;
    let name = kind.map(|kind| calculation_name(column, kind));
    let note = kind
        .filter(|kind| BREAK_THE_WEB_APP.contains(kind))
        .map(|_| {
            "The web app 0.22.6 shows \"Something went wrong\" when it opens a grid \
             that calculates an average, min, max or median at its foot. \
             Another calculation, or none, makes it open again."
        });
    if ctx.json {
        print_json(&json!({
            "view_id": view.id, "field_id": field.id, "name": field.name,
            "calculate": name, "value": shown, "notes": note.into_iter().collect::<Vec<_>>(),
            "update_bytes": bytes,
        }));
        return Ok(());
    }
    if let Some(note) = note {
        eprintln!("Note: {note}");
    }
    match (name, shown) {
        (Some(name), Some(shown)) => println!(
            "The foot of {} in {} shows {name}: {}",
            quoted(&field.name),
            quoted(&view.name),
            term_safe_line(&shown)
        ),
        _ => println!(
            "The foot of {} in {} shows no calculation",
            quoted(&field.name),
            quoted(&view.name)
        ),
    }
    Ok(())
}

pub(crate) fn in_view_order<'f>(
    fields: &'f [DatabaseField],
    view: &DatabaseView,
) -> Vec<&'f DatabaseField> {
    let mut ordered: Vec<&DatabaseField> = Vec::new();
    for id in &view.field_ids {
        if let Some(field) = fields.iter().find(|field| &field.id == id) {
            if !ordered.iter().any(|known| known.id == field.id) {
                ordered.push(field);
            }
        }
    }
    if let Some(primary) = fields.iter().find(|field| field.primary) {
        if !ordered.iter().any(|known| known.id == primary.id) {
            ordered.insert(0, primary);
        }
    }
    for field in fields {
        if !ordered.iter().any(|known| known.id == field.id) {
            ordered.push(field);
        }
    }
    ordered
}

pub(crate) async fn fields_in_view_order(
    open: &OpenDatabase<'_>,
    view_id: &str,
) -> Vec<DatabaseField> {
    let named = open.view_named(view_id).await.ok();
    let view = named
        .or_else(|| open.views.iter().find(|view| view.is_inline))
        .or_else(|| open.views.first());
    match view {
        Some(view) => in_view_order(&open.fields, view)
            .into_iter()
            .cloned()
            .collect(),
        None => open.fields.clone(),
    }
}

pub(crate) async fn open_with_fields_in_view_order<'a>(
    ctx: &'a Ctx,
    ws: &'a str,
    arg: &str,
) -> Result<OpenDatabase<'a>> {
    let (db, view) = crate::cmds::database_and_view(ctx, ws, arg).await?;
    let mut open = OpenDatabase::open(ctx, ws, &db).await?;
    open.fields = fields_in_view_order(&open, &view).await;
    Ok(open)
}

pub(crate) async fn field_ids_in_view_order(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    view_id: &str,
) -> Result<Vec<String>> {
    let open = OpenDatabase::open(ctx, ws, db).await?;
    Ok(fields_in_view_order(&open, view_id)
        .await
        .into_iter()
        .map(|field| field.id)
        .collect())
}

fn setting_of<'v>(view: &'v DatabaseView, field_id: &str) -> &'v Value {
    view.field_settings.get(field_id).unwrap_or(&Value::Null)
}

fn width_of(view: &DatabaseView, field_id: &str) -> i64 {
    setting_of(view, field_id)
        .get("width")
        .and_then(|width| serde_json::from_value::<Any>(width.clone()).ok())
        .and_then(|width| setting_number(&width))
        .map_or(DEFAULT_WIDTH, |width| width.round() as i64)
}

fn wraps(view: &DatabaseView, field_id: &str) -> bool {
    setting_of(view, field_id).get("wrap") == Some(&Value::Bool(true))
}

fn shows(view: &DatabaseView, field: &DatabaseField) -> bool {
    field.primary || number_in(setting_of(view, &field.id), "visibility") != Some(HIDDEN)
}

fn stored_calculation<'v>(view: &'v DatabaseView, field_id: &str) -> Option<&'v Value> {
    view.calculations
        .iter()
        .find(|entry| text_in(entry, "field_id") == field_id)
}

pub async fn fields(ctx: &Ctx, ws: &str, arg: &str) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let ordered = in_view_order(&open.fields, &view);
    let with_calculation: Vec<String> = ordered
        .iter()
        .filter(|field| {
            view.layout == LAYOUT_GRID && stored_calculation(&view, &field.id).is_some()
        })
        .map(|field| field.id.clone())
        .collect();
    let answers = if with_calculation.is_empty() {
        Vec::new()
    } else {
        answers_of(&open, &view, &with_calculation).await?
    };
    let listed: Vec<Value> = ordered
        .iter()
        .map(|field| {
            let column = column_of(&open.fields, field);
            let stored = with_calculation
                .contains(&field.id)
                .then(|| stored_calculation(&view, &field.id))
                .flatten();
            let calculation = stored.and_then(|entry| {
                let kind = number_in(entry, "ty")?;
                let field_answers = answers
                    .iter()
                    .find(|(id, _)| id == &field.id)
                    .map(|(_, all)| all.as_slice())
                    .unwrap_or(&[]);
                let (shown, _) = worked_out(column, kind, field, field_answers);
                Some(json!({
                    "calculate": calculation_name(column, kind),
                    "value": shown,
                    "stored_value": entry.get("calculation_value"),
                }))
            });
            json!({
                "field_id": field.id, "name": field.name,
                "type": field_type_name(field.field_type), "primary": field.primary,
                "visible": shows(&view, field), "width": width_of(&view, &field.id),
                "wrap": wraps(&view, &field.id), "calculation": calculation,
            })
        })
        .collect();
    if ctx.json {
        print_json(&json!({"view_id": view.id, "name": view.name, "fields": listed}));
        return Ok(());
    }
    let table: Vec<Vec<String>> = listed
        .iter()
        .map(|field| {
            let text = |key: &str| field[key].as_str().unwrap_or_default().to_string();
            let calculation = &field["calculation"];
            vec![
                term_safe_line(&text("name")),
                text("type"),
                if field["visible"] == json!(true) {
                    "shown"
                } else {
                    "hidden"
                }
                .to_string(),
                field["width"].to_string(),
                if field["wrap"] == json!(true) {
                    "on"
                } else {
                    "off"
                }
                .to_string(),
                if calculation.is_null() {
                    String::new()
                } else {
                    term_safe_line(&format!(
                        "{} {}",
                        calculation["calculate"].as_str().unwrap_or_default(),
                        calculation["value"].as_str().unwrap_or_default()
                    ))
                    .trim_end()
                    .to_string()
                },
            ]
        })
        .collect();
    print_table(
        &["FIELD", "TYPE", "SHOWN", "WIDTH", "WRAP", "CALCULATION"],
        &table,
    );
    Ok(())
}

pub async fn move_field(
    ctx: &Ctx,
    ws: &str,
    arg: &str,
    token: &str,
    place: &FieldSpot,
) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let field = open.field(token)?.clone();
    let (anchor_token, before) = match (&place.before, &place.after) {
        (Some(anchor), _) => (anchor, true),
        (_, Some(anchor)) => (anchor, false),
        _ => {
            return Err(Error::Validation(
                "Say where the field goes with --before or --after.".into(),
            ))
        }
    };
    let anchor = open.field(anchor_token)?.clone();
    let spot = if before {
        Spot::Before(anchor.id.clone())
    } else {
        Spot::After(anchor.id.clone())
    };
    let changed = place_field(&open.doc, &open.id, &view.id, &field.id, &spot)?;
    let bytes = if changed { open.save().await? } else { 0 };
    let moved = crate::view_settings::reread(&open, &view.id)?;
    let order: Vec<&str> = in_view_order(&open.fields, &moved)
        .iter()
        .map(|field| field.name.as_str())
        .collect();
    if ctx.json {
        print_json(&json!({
            "view_id": view.id, "field_id": field.id, "name": field.name,
            "order": order, "changed": changed, "update_bytes": bytes,
        }));
        return Ok(());
    }
    let names: Vec<String> = order.iter().map(|name| quoted(name)).collect();
    println!(
        "Fields of {}{}: {}",
        quoted(&view.name),
        if changed { "" } else { " (no change)" },
        names.join(", ")
    );
    Ok(())
}

pub async fn insert_spot(ctx: &Ctx, ws: &str, db: &str, spot: &Spot) -> Result<Spot> {
    let open = OpenDatabase::open(ctx, ws, db).await?;
    let anchor = open.field(spot.anchor())?;
    Ok(match spot {
        Spot::Before(_) => Spot::Before(anchor.id.clone()),
        _ => Spot::After(anchor.id.clone()),
    })
}

pub async fn place_in_every_view(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    field_id: &str,
    spot: &Spot,
) -> Result<()> {
    let open = OpenDatabase::open(ctx, ws, db).await?;
    let mut changed = false;
    for view in views_holding(&open.views, &[field_id, spot.anchor()]) {
        changed |= place_field(&open.doc, &open.id, &view.id, field_id, spot)?;
    }
    if changed {
        open.save().await?;
    }
    Ok(())
}

pub fn views_holding<'v>(views: &'v [DatabaseView], field_ids: &[&str]) -> Vec<&'v DatabaseView> {
    views
        .iter()
        .filter(|view| {
            field_ids
                .iter()
                .all(|id| view.field_ids.iter().any(|known| known == id))
        })
        .collect()
}

async fn set_one(
    ctx: &Ctx,
    ws: &str,
    arg: &str,
    token: &str,
    key: &str,
    value: Any,
) -> Result<(DatabaseView, DatabaseField, usize)> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let field = open.field(token)?.clone();
    let changed = set_field_setting(
        &open.doc,
        &open.id,
        &field.id,
        std::slice::from_ref(&view.id),
        key,
        &value,
    )?;
    if changed > 0 {
        open.save().await?;
    }
    Ok((view, field, changed))
}

pub async fn width(ctx: &Ctx, ws: &str, arg: &str, token: &str, pixels: u32) -> Result<()> {
    if pixels < MIN_WIDTH {
        return Err(Error::Validation(format!(
            "A column is at least {MIN_WIDTH} pixels wide, as in the web app."
        )));
    }
    let (view, field, changed) =
        set_one(ctx, ws, arg, token, "width", Any::from(i64::from(pixels))).await?;
    if ctx.json {
        print_json(&json!({
            "view_id": view.id, "field_id": field.id, "name": field.name,
            "width": pixels, "changed": changed > 0,
        }));
        return Ok(());
    }
    println!(
        "Field {} is {pixels} pixels wide in {}{}",
        quoted(&field.name),
        quoted(&view.name),
        if changed == 0 {
            " (it already was)"
        } else {
            ""
        }
    );
    Ok(())
}

pub async fn wrap(ctx: &Ctx, ws: &str, arg: &str, token: &str, switch: Switch) -> Result<()> {
    let on = switch == Switch::On;
    let (view, field, changed) = set_one(ctx, ws, arg, token, "wrap", Any::Bool(on)).await?;
    if ctx.json {
        print_json(&json!({
            "view_id": view.id, "field_id": field.id, "name": field.name,
            "wrap": on, "changed": changed > 0,
        }));
        return Ok(());
    }
    println!("{}", wrap_line(&field.name, &view.name, on, changed > 0));
    Ok(())
}

fn wrap_line(field: &str, view: &str, on: bool, changed: bool) -> String {
    format!(
        "Field {} {} its text in {}{}",
        quoted(field),
        if on { "wraps" } else { "does not wrap" },
        quoted(view),
        match (changed, on) {
            (true, _) => "",
            (false, true) => " (it already did)",
            (false, false) => " (it already did not)",
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrap_switch_that_changes_nothing_says_so_in_words_that_fit_the_switch() {
        assert_eq!(
            wrap_line("Type", "Grid", true, false),
            "Field \"Type\" wraps its text in \"Grid\" (it already did)"
        );
        assert_eq!(
            wrap_line("Type", "Grid", false, false),
            "Field \"Type\" does not wrap its text in \"Grid\" (it already did not)"
        );
        assert_eq!(
            wrap_line("Type", "Grid", false, true),
            "Field \"Type\" does not wrap its text in \"Grid\""
        );
    }

    fn field(field_type: i64) -> DatabaseField {
        DatabaseField {
            id: "f".into(),
            name: "Price".into(),
            field_type,
            primary: false,
            option: json!({}),
            options_by_type: json!({}),
        }
    }

    fn number_answer(value: f64) -> Answer {
        Answer::new(value.to_string(), Meaning::Number(value))
    }

    #[test]
    fn a_number_field_offers_the_sums_and_a_text_field_only_counts() {
        let price = field(1);
        assert_eq!(
            calculation_in(Column::Number, &price, "Sum").unwrap(),
            Some(4)
        );
        assert_eq!(
            calculation_in(Column::Number, &price, "none").unwrap(),
            None
        );
        let refused = calculation_in(Column::Plain, &price, "sum").unwrap_err();
        assert!(refused
            .to_string()
            .contains("count, count-empty, count-filled"));
    }

    #[test]
    fn a_checkbox_counts_ticks_with_the_kinds_of_empty_and_filled() {
        let done = field(FIELD_TYPE_CHECKBOX);
        assert_eq!(
            calculation_in(Column::Checkbox, &done, "count-checked").unwrap(),
            Some(FILLED)
        );
        assert_eq!(
            calculation_in(Column::Checkbox, &done, "count-unchecked").unwrap(),
            Some(EMPTY)
        );
        assert_eq!(
            calculation_name(Column::Checklist, FILLED),
            "count-completed"
        );
        let answers = [
            Answer::new("Yes", Meaning::Check(true)),
            Answer::new("No", Meaning::Check(false)),
            Answer::new("No", Meaning::Check(false)),
        ];
        assert_eq!(worked_out(Column::Checkbox, FILLED, &done, &answers).0, "1");
        assert_eq!(worked_out(Column::Checkbox, EMPTY, &done, &answers).0, "2");
    }

    #[test]
    fn counts_are_stored_as_numbers_and_sums_as_text() {
        let price = field(1);
        let answers = [number_answer(7.5), number_answer(10.0), Answer::nothing()];
        assert_eq!(
            worked_out(Column::Number, COUNT, &price, &answers),
            ("3".to_string(), number(3))
        );
        assert_eq!(
            worked_out(Column::Number, EMPTY, &price, &answers),
            ("1".to_string(), number(1))
        );
        assert_eq!(
            worked_out(Column::Number, 4, &price, &answers),
            ("17.5".to_string(), Any::from("17.5"))
        );
        assert_eq!(
            worked_out(Column::Number, 0, &price, &answers).1,
            Any::from("8.75")
        );
        assert_eq!(
            worked_out(
                Column::Number,
                2,
                &price,
                &[number_answer(1.0), number_answer(9.0), number_answer(4.0)]
            )
            .0,
            "4"
        );
    }

    #[test]
    fn a_sum_of_no_numbers_is_empty() {
        let price = field(1);
        assert_eq!(
            worked_out(Column::Number, 4, &price, &[Answer::nothing()]),
            (String::new(), Any::from(""))
        );
    }

    #[test]
    fn a_width_or_a_wrap_left_unset_is_the_default() {
        let view = DatabaseView {
            field_settings: json!({"a": {"width": "250", "wrap": true}, "b": {"width": 90}, "c": {}}),
            ..DatabaseView::default()
        };
        assert_eq!(width_of(&view, "a"), 250);
        assert_eq!(width_of(&view, "b"), 90);
        assert_eq!(width_of(&view, "c"), DEFAULT_WIDTH);
        assert!(wraps(&view, "a"));
        assert!(!wraps(&view, "b"));
    }

    #[test]
    fn the_fields_follow_the_order_of_the_view_also_before_the_primary_field() {
        let mut name = field(0);
        name.id = "n".into();
        name.primary = true;
        let mut a = field(0);
        a.id = "a".into();
        let mut b = field(0);
        b.id = "b".into();
        let fields = vec![name, a, b];
        let view = DatabaseView {
            field_ids: vec!["b".into(), "n".into()],
            ..DatabaseView::default()
        };
        let ids: Vec<&str> = in_view_order(&fields, &view)
            .iter()
            .map(|field| field.id.as_str())
            .collect();
        assert_eq!(ids, ["b", "n", "a"]);
    }

    #[test]
    fn a_primary_field_the_view_does_not_list_comes_first() {
        let mut name = field(0);
        name.id = "n".into();
        name.primary = true;
        let mut a = field(0);
        a.id = "a".into();
        let mut b = field(0);
        b.id = "b".into();
        let fields = vec![a, name, b];
        let view = DatabaseView {
            field_ids: vec!["b".into(), "a".into()],
            ..DatabaseView::default()
        };
        let ids: Vec<&str> = in_view_order(&fields, &view)
            .iter()
            .map(|field| field.id.as_str())
            .collect();
        assert_eq!(ids, ["n", "b", "a"]);
    }
}
