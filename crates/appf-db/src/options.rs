use appf_core::collab_edit::{FIELD_TYPE_MULTI_SELECT, FIELD_TYPE_SINGLE_SELECT};
use appf_core::collab_fields::DatabaseField;
use appf_core::collab_view_settings::{
    delete_options, move_option, moved_in_list, rename_option, set_option_color, OptionPlace,
};
use appf_core::output::{print_json, print_table, term_safe_line};
use appf_core::{Ctx, Error, Result};
use clap::{ArgGroup, Args};
use serde_json::{json, Value};

use crate::book::{Book, Meaning};
use crate::cmds::resolve_database;
use crate::open::OpenDatabase;
use crate::view_settings::{color_shown, option_color_word};

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("place").required(true).args(["before", "after", "first", "last"])))]
pub struct OptionSpot {
    #[arg(
        long,
        value_name = "OPTION",
        allow_hyphen_values = true,
        help = "Put the option just before this option"
    )]
    pub before: Option<String>,
    #[arg(
        long,
        value_name = "OPTION",
        allow_hyphen_values = true,
        help = "Put the option just after this option"
    )]
    pub after: Option<String>,
    #[arg(long, help = "Put the option first")]
    pub first: bool,
    #[arg(long, help = "Put the option last")]
    pub last: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub color: String,
}

impl Choice {
    fn to_json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "color": color_shown(&self.color)})
    }
}

fn quoted(text: &str) -> String {
    term_safe_line(&format!("{text:?}"))
}

pub fn choices(field: &DatabaseField) -> Vec<Choice> {
    let parsed: Value = match field.option.get("content") {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_default(),
        Some(other) => other.clone(),
        None => Value::Null,
    };
    let text = |item: &Value, key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    parsed
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| Choice {
            id: text(item, "id"),
            name: text(item, "name"),
            color: text(item, "color"),
        })
        .collect()
}

fn need_a_select(field: &DatabaseField) -> Result<()> {
    if matches!(
        field.field_type,
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT
    ) {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "Field {} is not a select or multi select field, so it has no options.",
        quoted(&field.name)
    )))
}

pub fn pick_choice<'c>(
    choices: &'c [Choice],
    field: &DatabaseField,
    token: &str,
) -> Result<&'c Choice> {
    if let Some(by_id) = choices.iter().find(|choice| choice.id == token) {
        return Ok(by_id);
    }
    let wanted = token.trim().to_lowercase();
    let named: Vec<&Choice> = choices
        .iter()
        .filter(|choice| choice.name.trim().to_lowercase() == wanted)
        .collect();
    match named.as_slice() {
        [one] => Ok(one),
        [] => {
            let names: Vec<String> = choices.iter().map(|choice| quoted(&choice.name)).collect();
            Err(Error::Validation(format!(
                "Field {} has no option {} (options: {}).",
                quoted(&field.name),
                quoted(token),
                if names.is_empty() {
                    "none".to_string()
                } else {
                    names.join(", ")
                }
            )))
        }
        many => {
            let ids: Vec<&str> = many.iter().map(|choice| choice.id.as_str()).collect();
            Err(Error::Validation(format!(
                "{} options of field {} are named {}. Give the option id instead: {}.",
                many.len(),
                quoted(&field.name),
                quoted(token),
                ids.join(", ")
            )))
        }
    }
}

pub fn place_of(
    spot: &OptionSpot,
    choices: &[Choice],
    field: &DatabaseField,
) -> Result<OptionPlace> {
    let anchor = |token: &str| pick_choice(choices, field, token).map(|choice| choice.id.clone());
    Ok(match (&spot.before, &spot.after, spot.first) {
        (Some(token), _, _) => OptionPlace::Before(anchor(token)?),
        (_, Some(token), _) => OptionPlace::After(anchor(token)?),
        (_, _, true) => OptionPlace::First,
        _ => OptionPlace::Last,
    })
}

pub fn in_new_order(choices: &[Choice], moving: &str, place: &OptionPlace) -> Vec<Choice> {
    let ids: Vec<String> = choices.iter().map(|choice| choice.id.clone()).collect();
    let mut order = choices.to_vec();
    if let Some((from, to)) = moved_in_list(&ids, moving, place, |_| true) {
        let choice = order.remove(from);
        order.insert(to, choice);
    }
    order
}

pub fn name_taken_by<'c>(choices: &'c [Choice], own_id: &str, name: &str) -> Option<&'c Choice> {
    let wanted = name.trim().to_lowercase();
    choices
        .iter()
        .find(|choice| choice.id != own_id && choice.name.trim().to_lowercase() == wanted)
}

struct Opened<'a> {
    open: OpenDatabase<'a>,
    field: DatabaseField,
    choices: Vec<Choice>,
}

async fn open_field<'a>(
    ctx: &'a Ctx,
    ws: &'a str,
    db_arg: &str,
    token: &str,
) -> Result<Opened<'a>> {
    let db = resolve_database(ctx, ws, db_arg).await?;
    let open = OpenDatabase::open(ctx, ws, &db).await?;
    let field = open.field(token)?.clone();
    need_a_select(&field)?;
    let choices = choices(&field);
    Ok(Opened {
        open,
        field,
        choices,
    })
}

fn listed(field: &DatabaseField, choices: &[Choice]) -> Value {
    json!({
        "field_id": field.id,
        "name": field.name,
        "options": choices.iter().map(Choice::to_json).collect::<Vec<_>>(),
    })
}

fn print_choices(choices: &[Choice]) {
    let table: Vec<Vec<String>> = choices
        .iter()
        .map(|choice| {
            vec![
                term_safe_line(&choice.name),
                term_safe_line(&choice.id),
                color_shown(&choice.color),
            ]
        })
        .collect();
    print_table(&["OPTION", "ID", "COLOR"], &table);
}

pub async fn list(ctx: &Ctx, ws: &str, db_arg: &str, token: &str) -> Result<()> {
    let Opened { field, choices, .. } = open_field(ctx, ws, db_arg, token).await?;
    if ctx.json {
        print_json(&listed(&field, &choices));
    } else if choices.is_empty() {
        println!("Field {} has no options.", quoted(&field.name));
    } else {
        print_choices(&choices);
    }
    Ok(())
}

pub async fn move_to(
    ctx: &Ctx,
    ws: &str,
    db_arg: &str,
    token: &str,
    option: &str,
    spot: &OptionSpot,
) -> Result<()> {
    let opened = open_field(ctx, ws, db_arg, token).await?;
    let (open, field) = (&opened.open, &opened.field);
    let choice = pick_choice(&opened.choices, field, option)?.clone();
    let place = place_of(spot, &opened.choices, field)?;
    let moved = move_option(&open.doc, &open.id, &field.id, &choice.id, &place)?;
    let changed = moved.option_moved || moved.board_columns > 0;
    let bytes = if changed { open.save().await? } else { 0 };
    let order = in_new_order(&opened.choices, &choice.id, &place);
    if ctx.json {
        let mut out = listed(field, &order);
        out["moved"] = json!(choice.id);
        out["changed"] = json!(changed);
        out["board_columns_moved"] = json!(moved.board_columns);
        out["update_bytes"] = json!(bytes);
        print_json(&out);
        return Ok(());
    }
    let names: Vec<String> = order.iter().map(|choice| quoted(&choice.name)).collect();
    println!(
        "Options of field {}{}: {}",
        quoted(&field.name),
        if changed { "" } else { " (no change)" },
        names.join(", ")
    );
    if moved.board_columns > 0 {
        println!(
            "Moved its column in {} board(s) grouped by this field.",
            moved.board_columns
        );
    }
    Ok(())
}

pub async fn rename(
    ctx: &Ctx,
    ws: &str,
    db_arg: &str,
    token: &str,
    option: &str,
    new_name: &str,
) -> Result<()> {
    let new_name = new_name.trim();
    if new_name.is_empty() {
        return Err(Error::Validation(
            "The new option name must not be empty.".into(),
        ));
    }
    let opened = open_field(ctx, ws, db_arg, token).await?;
    let (open, field) = (&opened.open, &opened.field);
    let choice = pick_choice(&opened.choices, field, option)?.clone();
    if let Some(holder) = name_taken_by(&opened.choices, &choice.id, new_name) {
        return Err(Error::Validation(format!(
            "Field {} already has an option named {}: {} (option id {}). Nothing was changed. \
             Give another name, or rename that option first.",
            quoted(&field.name),
            quoted(new_name),
            quoted(&holder.name),
            term_safe_line(&holder.id)
        )));
    }
    let changed = choice.name != new_name;
    let mut bytes = 0;
    if changed {
        rename_option(&open.doc, &open.id, &field.id, &choice.id, new_name)?;
        bytes = open.save().await?;
    }
    if ctx.json {
        print_json(&json!({
            "field_id": field.id, "option_id": choice.id, "old_name": choice.name,
            "name": new_name, "changed": changed, "update_bytes": bytes,
        }));
    } else if changed {
        println!(
            "Renamed option {} of field {} to {} ({}); the cells that hold it keep it",
            quoted(&choice.name),
            quoted(&field.name),
            quoted(new_name),
            term_safe_line(&choice.id)
        );
    } else {
        println!(
            "Option {} already has the name {}.",
            term_safe_line(&choice.id),
            quoted(new_name)
        );
    }
    Ok(())
}

pub async fn color(
    ctx: &Ctx,
    ws: &str,
    db_arg: &str,
    token: &str,
    option: &str,
    color: &str,
) -> Result<()> {
    let stored = option_color_word(color)?;
    let opened = open_field(ctx, ws, db_arg, token).await?;
    let (open, field) = (&opened.open, &opened.field);
    let choice = pick_choice(&opened.choices, field, option)?.clone();
    let changed = choice.color != stored;
    let mut bytes = 0;
    if changed {
        set_option_color(&open.doc, &open.id, &field.id, &choice.id, stored)?;
        bytes = open.save().await?;
    }
    let shown = color_shown(stored);
    if ctx.json {
        print_json(&json!({
            "field_id": field.id, "option_id": choice.id, "name": choice.name,
            "old_color": color_shown(&choice.color), "color": shown,
            "changed": changed, "update_bytes": bytes,
        }));
    } else {
        println!(
            "Option {} of field {} is {shown}{}",
            quoted(&choice.name),
            quoted(&field.name),
            if changed { "" } else { " (it already was)" }
        );
    }
    Ok(())
}

pub fn holders(answers: &[Meaning], option_id: &str) -> usize {
    answers
        .iter()
        .filter(|meaning| matches!(meaning, Meaning::Options(ids) if ids.iter().any(|id| id == option_id)))
        .count()
}

async fn meanings_of(ctx: &Ctx, ws: &str, db: &str, field_id: &str) -> Result<Vec<Meaning>> {
    let open = OpenDatabase::open(ctx, ws, db).await?;
    let rows = open.row_ids();
    let wanted = [field_id.to_string()];
    let book = Book::load(ctx, ws, open, &rows, &wanted).await?;
    Ok(rows
        .iter()
        .map(|row| book.answer(db, row, field_id).meaning)
        .collect())
}

pub async fn rm(
    ctx: &Ctx,
    ws: &str,
    db_arg: &str,
    token: &str,
    tokens: &[String],
    yes: bool,
) -> Result<()> {
    let opened = open_field(ctx, ws, db_arg, token).await?;
    let (open, field) = (&opened.open, &opened.field);
    let mut gone: Vec<Choice> = Vec::new();
    for token in tokens {
        let choice = pick_choice(&opened.choices, field, token)?;
        if !gone.iter().any(|known| known.id == choice.id) {
            gone.push(choice.clone());
        }
    }
    let meanings = meanings_of(ctx, ws, &open.id, &field.id).await?;
    let counted: Vec<(Choice, usize)> = gone
        .into_iter()
        .map(|choice| {
            let held = holders(&meanings, &choice.id);
            (choice, held)
        })
        .collect();
    let described: Vec<Value> = counted
        .iter()
        .map(|(choice, held)| {
            let mut out = choice.to_json();
            out["cells"] = json!(held);
            out
        })
        .collect();
    if !yes {
        if ctx.json {
            print_json(
                &json!({"field_id": field.id, "name": field.name, "would_delete": described}),
            );
        } else {
            println!(
                "Would delete {} option(s) of field {} for good, with their columns in boards:",
                counted.len(),
                quoted(&field.name)
            );
            let table: Vec<Vec<String>> = counted
                .iter()
                .map(|(choice, held)| {
                    vec![
                        term_safe_line(&choice.name),
                        term_safe_line(&choice.id),
                        held.to_string(),
                    ]
                })
                .collect();
            print_table(&["OPTION", "ID", "CELLS"], &table);
        }
        return Err(Error::Validation(
            "Nothing was deleted. Run it again with --yes to delete these options.".into(),
        ));
    }
    let ids: Vec<String> = counted
        .iter()
        .map(|(choice, _)| choice.id.clone())
        .collect();
    delete_options(&open.doc, &open.id, &field.id, &ids)?;
    let bytes = open.save().await?;
    if ctx.json {
        print_json(&json!({
            "field_id": field.id, "name": field.name, "deleted": described, "update_bytes": bytes,
        }));
    } else {
        for (choice, held) in &counted {
            println!(
                "Deleted option {} ({}) of field {}; {held} cell(s) no longer hold it",
                quoted(&choice.name),
                term_safe_line(&choice.id),
                quoted(&field.name)
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(options: Value) -> DatabaseField {
        DatabaseField {
            id: "F2".into(),
            name: "Status".into(),
            field_type: FIELD_TYPE_SINGLE_SELECT,
            primary: false,
            option: json!({"content": json!({"disable_color": false, "options": options}).to_string()}),
            options_by_type: json!({}),
        }
    }

    fn status() -> DatabaseField {
        select(json!([
            {"id": "o1", "name": "Open", "color": "Purple"},
            {"id": "Done", "name": "Later", "color": "Pink"},
            {"id": "o3", "name": "Done", "color": "Charcoal"},
        ]))
    }

    #[test]
    fn the_options_are_read_in_the_order_of_the_field() {
        let ids: Vec<String> = choices(&status()).into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["o1", "Done", "o3"]);
        assert!(choices(&select(json!([]))).is_empty());
    }

    #[test]
    fn an_option_is_found_by_its_id_before_an_option_of_that_name() {
        let field = status();
        let all = choices(&field);
        assert_eq!(pick_choice(&all, &field, "Done").unwrap().name, "Later");
        assert_eq!(pick_choice(&all, &field, "o3").unwrap().name, "Done");
    }

    #[test]
    fn an_option_is_found_by_its_name_in_any_case() {
        let field = status();
        let all = choices(&field);
        assert_eq!(pick_choice(&all, &field, " oPEN ").unwrap().id, "o1");
        let unknown = pick_choice(&all, &field, "Gone").unwrap_err().to_string();
        assert!(unknown.contains("has no option \"Gone\""), "{unknown}");
        assert!(
            unknown.contains("\"Open\", \"Later\", \"Done\""),
            "{unknown}"
        );
    }

    #[test]
    fn two_options_of_one_name_ask_for_the_id() {
        let field = select(json!([
            {"id": "a1", "name": "Same", "color": "Purple"},
            {"id": "a2", "name": "same", "color": "Pink"},
        ]));
        let all = choices(&field);
        let refused = pick_choice(&all, &field, "SAME").unwrap_err().to_string();
        assert!(
            refused.contains("Give the option id instead: a1, a2"),
            "{refused}"
        );
    }

    #[test]
    fn a_new_name_another_option_has_is_taken_but_the_own_name_is_not() {
        let all = choices(&status());
        assert_eq!(
            name_taken_by(&all, "o1", " later ").map(|c| c.id.as_str()),
            Some("Done")
        );
        assert_eq!(name_taken_by(&all, "o1", "OPEN"), None);
        assert_eq!(name_taken_by(&all, "o1", "Fresh"), None);
    }

    #[test]
    fn the_place_names_the_other_option_by_its_id() {
        let field = status();
        let all = choices(&field);
        let spot = |before: Option<&str>, after: Option<&str>, first: bool| OptionSpot {
            before: before.map(str::to_string),
            after: after.map(str::to_string),
            first,
            last: !first && before.is_none() && after.is_none(),
        };
        assert_eq!(
            place_of(&spot(Some("open"), None, false), &all, &field).unwrap(),
            OptionPlace::Before("o1".into())
        );
        assert_eq!(
            place_of(&spot(None, Some("Done"), false), &all, &field).unwrap(),
            OptionPlace::After("Done".into())
        );
        assert_eq!(
            place_of(&spot(None, None, true), &all, &field).unwrap(),
            OptionPlace::First
        );
        assert_eq!(
            place_of(&spot(None, None, false), &all, &field).unwrap(),
            OptionPlace::Last
        );
        assert!(place_of(&spot(Some("nope"), None, false), &all, &field).is_err());
    }

    #[test]
    fn the_order_shown_after_a_move_is_the_order_written() {
        let all = choices(&status());
        let names = |order: Vec<Choice>| order.into_iter().map(|c| c.name).collect::<Vec<_>>();
        assert_eq!(
            names(in_new_order(&all, "o3", &OptionPlace::First)),
            ["Done", "Open", "Later"]
        );
        assert_eq!(
            names(in_new_order(&all, "o1", &OptionPlace::After("Done".into()))),
            ["Later", "Open", "Done"]
        );
    }

    #[test]
    fn a_field_that_is_not_a_select_field_has_no_options_to_work_on() {
        let mut text = status();
        text.field_type = 0;
        assert!(need_a_select(&text)
            .unwrap_err()
            .to_string()
            .contains("not a select"));
    }

    #[test]
    fn the_cells_holding_an_option_are_counted_also_in_a_multi_select() {
        let meanings = [
            Meaning::Options(vec!["o1".into()]),
            Meaning::Options(vec!["o2".into(), "o1".into()]),
            Meaning::Options(Vec::new()),
            Meaning::Nothing,
        ];
        assert_eq!(holders(&meanings, "o1"), 2);
        assert_eq!(holders(&meanings, "o2"), 1);
        assert_eq!(holders(&meanings, "o3"), 0);
    }
}
