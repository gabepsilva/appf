use appf_core::collab_edit::*;
use appf_core::collab_fields::{CellChange, DatabaseField, NewCell};
use appf_core::{Error, Result};
use appf_formula::plain_number;
use serde_json::{json, Map, Value};

use crate::book::{Answer, Book, Meaning};
use crate::held::Held;
use crate::kinds::field_type_name;
use crate::open::OpenDatabase;

fn is_select(field_type: i64) -> bool {
    matches!(
        field_type,
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT
    )
}

fn names_a_user_of_the_row(field_type: i64) -> bool {
    matches!(
        field_type,
        FIELD_TYPE_CREATED_BY | FIELD_TYPE_LAST_EDITED_BY
    )
}

fn time_of_the_row(field_type: i64) -> Option<&'static str> {
    match field_type {
        FIELD_TYPE_CREATED_TIME => Some("created_at"),
        FIELD_TYPE_LAST_EDITED_TIME => Some("last_modified"),
        _ => None,
    }
}

pub fn check(field: &DatabaseField, new_type: i64) -> Result<()> {
    if field.field_type == new_type {
        return Err(Error::Validation(format!(
            "Field {:?} is a {} field already. Change its settings with `appf db field set`.",
            field.name,
            field_type_name(new_type)
        )));
    }
    if field.primary {
        return Err(Error::Validation(format!(
            "Field {:?} is the primary field, which holds the titles of the rows. Its type stays text.",
            field.name
        )));
    }
    let two_way = field.option.get("is_two_way") == Some(&json!(true));
    if field.field_type == FIELD_TYPE_RELATION && two_way {
        return Err(Error::Validation(format!(
            "Field {:?} is one side of a two-way relation. Make it one-way first with \
             `appf db field set DB FIELD --one-way --yes`, which deletes the field on the other side.",
            field.name
        )));
    }
    Ok(())
}

fn option_names(book: &Book, db: &str, rows: &[String], field: &DatabaseField) -> Vec<String> {
    let mut names = Vec::new();
    match field.field_type {
        FIELD_TYPE_CHECKBOX => names.extend(["Yes".to_string(), "No".to_string()]),
        FIELD_TYPE_RICH_TEXT | FIELD_TYPE_FORMULA => {
            for row in rows {
                let text = book.answer(db, row, &field.id).text;
                names.extend(text.split(',').map(|name| name.trim().to_string()));
            }
        }
        FIELD_TYPE_CHECKLIST => {
            for row in rows {
                if let Some(Held::Tasks(tasks)) = book.held_in(db, row, field) {
                    names.extend(tasks.into_iter().map(|(name, _)| name));
                }
            }
        }
        _ => {}
    }
    names.retain(|name| !name.is_empty());
    names
}

fn give_options(option: &mut Value, names: &[String]) -> Result<()> {
    let content = option.get("content").and_then(Value::as_str);
    let mut content: Value = serde_json::from_str(content.unwrap_or("{}"))
        .map_err(|e| Error::Other(format!("The options of this field cannot be read ({e}).")))?;
    let known = content.get("options").and_then(Value::as_array).cloned();
    let options = with_select_options(known.unwrap_or_default(), names);
    if content.get("disable_color").is_none() {
        content["disable_color"] = json!(false);
    }
    content["options"] = Value::Array(options);
    option["content"] = json!(content.to_string());
    Ok(())
}

fn cell_of_a_result(answer: &Answer, new_type: i64) -> (i64, Map<String, Value>) {
    let entries = |data: String| Map::from_iter([("data".to_string(), json!(data))]);
    match (&answer.meaning, new_type) {
        (Meaning::Number(number), FIELD_TYPE_NUMBER) => (new_type, entries(plain_number(*number))),
        (Meaning::Check(flag), FIELD_TYPE_CHECKBOX) => {
            (new_type, entries(if *flag { "Yes" } else { "No" }.into()))
        }
        (Meaning::Date(date), FIELD_TYPE_DATE_TIME) => {
            let mut cell = entries(date.start.seconds().to_string());
            let end = date.end.filter(|end| *end != date.start);
            cell.insert("include_time".into(), json!(date.with_time));
            cell.insert("is_range".into(), json!(end.is_some()));
            if let Some(end) = end {
                cell.insert("end_timestamp".into(), json!(end.seconds().to_string()));
            }
            (new_type, cell)
        }
        _ => (FIELD_TYPE_RICH_TEXT, entries(answer.text.clone())),
    }
}

pub async fn plan(
    open: &OpenDatabase<'_>,
    field: &DatabaseField,
    new_type: i64,
    option: &mut Value,
) -> Result<Vec<(String, Vec<CellChange>)>> {
    let old_type = field.field_type;
    if is_select(old_type) && is_select(new_type) {
        if let Some(content) = field.option.get("content") {
            option["content"] = content.clone();
        }
        return Ok(Vec::new());
    }
    let rows = open.row_ids();
    let for_every_row = |field_type: i64, cell: &dyn Fn(&str) -> Option<NewCell>| {
        rows.iter()
            .filter_map(|row| {
                let change = CellChange {
                    field_id: field.id.clone(),
                    field_type,
                    cell: cell(row)?,
                };
                Some((row.clone(), vec![change]))
            })
            .collect::<Vec<_>>()
    };
    if names_a_user_of_the_row(old_type) || names_a_user_of_the_row(new_type) {
        return Ok(for_every_row(old_type, &|_| Some(NewCell::Gone)));
    }
    let time = time_of_the_row(old_type);
    let from_a_formula = old_type == FIELD_TYPE_FORMULA;
    if !is_select(new_type) && time.is_none() && !from_a_formula {
        return Ok(Vec::new());
    }
    let again = OpenDatabase::open(open.ctx, open.ws, &open.id).await?;
    let wanted = [field.id.clone()];
    let book = Book::load(open.ctx, open.ws, again, &rows, &wanted).await?;
    if is_select(new_type) {
        give_options(option, &option_names(&book, &open.id, &rows, field))?;
    }
    if let Some(key) = time {
        return Ok(for_every_row(old_type, &|row| {
            let stamp = book.entry_of_row(&open.id, row, key)?;
            let data = Map::from_iter([("data".to_string(), json!(stamp))]);
            Some(NewCell::Entries(data))
        }));
    }
    let is_rewritten = |row: &String| {
        from_a_formula
            || (old_type == FIELD_TYPE_RICH_TEXT && book.is_converted(&open.id, row, field))
    };
    Ok(rows
        .iter()
        .filter(|row| is_rewritten(row))
        .map(|row| {
            let answer = book.answer(&open.id, row, &field.id);
            let (field_type, cell) = if answer.text.is_empty() {
                (new_type, NewCell::Gone)
            } else {
                let (field_type, entries) = cell_of_a_result(&answer, new_type);
                (field_type, NewCell::Entries(entries))
            };
            let change = CellChange {
                field_id: field.id.clone(),
                field_type,
                cell,
            };
            (row.clone(), vec![change])
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use appf_formula::{DateValue, Moment};

    fn field(field_type: i64, primary: bool, option: Value) -> DatabaseField {
        DatabaseField {
            id: "f".into(),
            name: "State".into(),
            field_type,
            primary,
            option,
            options_by_type: json!({}),
        }
    }

    #[test]
    fn a_type_change_that_loses_something_elsewhere_is_refused() {
        let refused = |field: &DatabaseField, to: i64| check(field, to).unwrap_err().to_string();
        let text = field(FIELD_TYPE_RICH_TEXT, false, json!({}));
        assert!(refused(&text, FIELD_TYPE_RICH_TEXT).contains("a text field already"));
        assert!(check(&text, FIELD_TYPE_NUMBER).is_ok());
        let title = field(FIELD_TYPE_RICH_TEXT, true, json!({}));
        assert!(refused(&title, FIELD_TYPE_NUMBER).contains("primary field"));
        let relation = field(FIELD_TYPE_RELATION, false, json!({"is_two_way": true}));
        assert!(refused(&relation, FIELD_TYPE_RICH_TEXT).contains("two-way relation"));
    }

    #[test]
    fn new_options_join_the_old_ones_once() {
        let old = json!({"disable_color": true, "options": [
            {"id": "a", "name": "red", "color": "Purple"}
        ]});
        let mut option = json!({"content": old.to_string()});
        let names = ["red", "blue", "blue"].map(String::from);
        give_options(&mut option, &names).expect("options");
        let content = option["content"].as_str().expect("a text");
        let content: Value = serde_json::from_str(content).expect("JSON");
        assert_eq!(content["disable_color"], true);
        assert_eq!(content["options"][0]["id"], "a");
        assert_eq!(content["options"][1]["name"], "blue");
        assert_eq!(content["options"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn a_result_is_kept_as_it_was_shown_or_as_its_own_kind() {
        let number = Answer::new("$2.50", Meaning::Number(2.5));
        let (kind, cell) = cell_of_a_result(&number, FIELD_TYPE_NUMBER);
        assert_eq!((kind, &cell["data"]), (FIELD_TYPE_NUMBER, &json!("2.5")));
        let (kind, cell) = cell_of_a_result(&number, FIELD_TYPE_SINGLE_SELECT);
        assert_eq!(
            (kind, &cell["data"]),
            (FIELD_TYPE_RICH_TEXT, &json!("$2.50"))
        );
        let start = Moment::from_seconds(1_797_336_000);
        let date = Answer::new("today", Meaning::Date(DateValue::single(start, true)));
        let (kind, cell) = cell_of_a_result(&date, FIELD_TYPE_DATE_TIME);
        assert_eq!(kind, FIELD_TYPE_DATE_TIME);
        assert_eq!(cell["data"], "1797336000");
        assert_eq!(cell["include_time"], true);
        assert!(!cell.contains_key("end_timestamp"));
    }
}
