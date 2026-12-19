use appf_core::collab_edit::*;
use appf_core::collab_fields::DatabaseField;
use appf_formula::{Clock, DateValue, Moment, NumberFormat};
use serde_json::Value;

use crate::cells::milliseconds;
use crate::values::number_in;

#[derive(Debug, Clone, PartialEq)]
pub enum Held {
    Blank,
    Text(String),
    Number(String),
    Check(bool),
    Date(DateValue),
    Options(Vec<String>),
    Tasks(Vec<(String, bool)>),
    People(Vec<String>),
    User(String),
    Rows(Vec<String>),
    Files(Vec<String>),
    Length(i64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SelectOption {
    pub id: String,
    pub name: String,
}

impl SelectOption {
    pub fn is_called(&self, name: &str) -> bool {
        self.id == name || self.name.trim().to_lowercase() == name.trim().to_lowercase()
    }
}

pub fn stored_content(option: &Value) -> Value {
    match option.get("content") {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_default(),
        Some(content) => content.clone(),
        None => Value::Null,
    }
}

pub fn select_options(option: &Value) -> Vec<SelectOption> {
    let content = stored_content(option);
    let text = |item: &Value, key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    content
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| SelectOption {
            id: text(item, "id"),
            name: text(item, "name"),
        })
        .collect()
}

fn plain_text(data: &Value) -> Option<String> {
    match data {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn list_of_texts(data: &Value) -> Vec<String> {
    let parsed;
    let items = match data {
        Value::Array(items) => items.as_slice(),
        Value::String(text) => {
            parsed = serde_json::from_str::<Vec<Value>>(text).unwrap_or_default();
            parsed.as_slice()
        }
        _ => &[],
    };
    let mut texts: Vec<String> = Vec::new();
    for text in items.iter().filter_map(plain_text) {
        if !text.is_empty() && !texts.contains(&text) {
            texts.push(text);
        }
    }
    texts
}

fn is_checked(text: &str) -> bool {
    matches!(
        text.trim().to_lowercase().as_str(),
        "yes" | "true" | "1" | "checked" | "x" | "[x]" | "on"
    )
}

pub fn moment(data: &Value) -> Option<Moment> {
    const FIRST_READ_AS_MILLISECONDS: f64 = 1e12;
    let number = match data {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    let in_milliseconds = number.abs() > FIRST_READ_AS_MILLISECONDS;
    let milliseconds = if in_milliseconds {
        number
    } else {
        number * 1000.0
    };
    milliseconds
        .is_finite()
        .then_some(Moment(milliseconds as i64))
}

fn tasks(text: &str) -> Vec<(String, bool)> {
    let Ok(list) = serde_json::from_str::<Value>(text) else {
        return tasks_in_lines(text);
    };
    let ticked = list_of_texts(list.get("selected_option_ids").unwrap_or(&Value::Null));
    select_options(&serde_json::json!({"content": list}))
        .into_iter()
        .map(|task| {
            let done = ticked.contains(&task.id);
            (task.name, done)
        })
        .collect()
}

fn tasks_in_lines(text: &str) -> Vec<(String, bool)> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let line = line.strip_prefix("- ").unwrap_or(line);
            for (mark, done) in [("[x]", true), ("[X]", true), ("[ ]", false)] {
                if let Some(name) = line.strip_prefix(mark) {
                    return (name.trim().to_string(), done);
                }
            }
            (line.to_string(), false)
        })
        .collect()
}

fn numbers_in(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        let mut end = if bytes[at] == b'-' { at + 1 } else { at };
        if !digit(end) {
            at += 1;
            continue;
        }
        while digit(end) {
            end += 1;
        }
        if bytes.get(end) == Some(&b'.') && digit(end + 1) {
            end += 1;
            while digit(end) {
                end += 1;
            }
        }
        found.push(&text[start..end]);
        at = end;
    }
    found
}

fn number_read_from_text(text: &str, format: NumberFormat) -> Option<String> {
    let found = numbers_in(text);
    if format == NumberFormat::PLAIN {
        let trimmed = text.trim();
        if trimmed.contains(['e', 'E']) {
            if let Ok(value) = trimmed.parse::<f64>() {
                return value.is_finite().then(|| appf_formula::plain_number(value));
            }
        }
        if trimmed.starts_with('.') && trimmed.parse::<f64>().is_ok() {
            return Some(format!("0{trimmed}"));
        }
        return found.first().map(|number| (*number).to_string());
    }
    let joined = found.concat();
    let unsigned = joined.trim_start_matches('-');
    let sign = if text.starts_with('-') { "-" } else { "" };
    (!unsigned.is_empty()).then(|| format!("{sign}{unsigned}"))
}

pub fn number_format(option: &Value) -> NumberFormat {
    NumberFormat::from_id(number_in(option, "format").unwrap_or(0))
}

fn option_by_type(field: &DatabaseField, field_type: i64) -> &Value {
    field
        .options_by_type
        .get(field_type.to_string())
        .unwrap_or(&Value::Null)
}

fn chosen_ids(data: &str, options: &[SelectOption]) -> Vec<String> {
    data.split(',')
        .map(str::trim)
        .filter_map(|part| {
            options
                .iter()
                .find(|option| option.id == part || option.name == part)
        })
        .map(|option| option.id.clone())
        .collect()
}

fn named(options: &[SelectOption], name: &str) -> Held {
    let id = options
        .iter()
        .find(|option| option.name == name)
        .map(|option| option.id.clone());
    Held::Options(id.into_iter().collect())
}

fn stored_type(field: &DatabaseField, cell: &Value) -> i64 {
    number_in(cell, "source_field_type")
        .or_else(|| number_in(cell, "field_type"))
        .unwrap_or(field.field_type)
}

fn filled_cell<'r>(field: &DatabaseField, row: &'r Value) -> Option<&'r Value> {
    row.get("cells")
        .and_then(|cells| cells.get(&field.id))
        .filter(|cell| cell.get("data").is_some_and(|data| !data.is_null()))
}

pub fn is_of_another_type(field: &DatabaseField, row: &Value) -> bool {
    let has_own_cells = !matches!(
        field.field_type,
        FIELD_TYPE_CREATED_TIME
            | FIELD_TYPE_LAST_EDITED_TIME
            | FIELD_TYPE_CREATED_BY
            | FIELD_TYPE_LAST_EDITED_BY
            | FIELD_TYPE_FORMULA
            | FIELD_TYPE_ROLLUP
    );
    has_own_cells
        && filled_cell(field, row).is_some_and(|cell| stored_type(field, cell) != field.field_type)
}

pub struct CellReader<'a> {
    pub clock: &'a Clock,
    pub text_of_date: &'a dyn Fn(&DateValue, &Value) -> String,
}

impl CellReader<'_> {
    pub fn read(&self, field: &DatabaseField, row: &Value) -> Held {
        match field.field_type {
            FIELD_TYPE_CREATED_TIME => return time_of(row, "created_at"),
            FIELD_TYPE_LAST_EDITED_TIME => return time_of(row, "last_modified"),
            FIELD_TYPE_CREATED_BY => return user_of(row, "created_by"),
            FIELD_TYPE_LAST_EDITED_BY => return user_of(row, "last_edited_by"),
            _ => {}
        }
        let Some(cell) = filled_cell(field, row) else {
            return Held::Blank;
        };
        let stored = stored_type(field, cell);
        if stored == field.field_type {
            self.of_its_own_type(field, cell)
        } else {
            self.converted(field, cell, stored)
        }
    }

    fn of_its_own_type(&self, field: &DatabaseField, cell: &Value) -> Held {
        let data = &cell["data"];
        let text = plain_text(data).unwrap_or_default();
        match field.field_type {
            FIELD_TYPE_NUMBER if text.trim().is_empty() => Held::Blank,
            FIELD_TYPE_NUMBER => Held::Number(text.trim().to_string()),
            FIELD_TYPE_DATE_TIME => date_in(cell),
            FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT => {
                Held::Options(chosen_ids(&text, &select_options(&field.option)))
            }
            FIELD_TYPE_CHECKBOX => Held::Check(is_checked(&text)),
            FIELD_TYPE_CHECKLIST if text.is_empty() => Held::Blank,
            FIELD_TYPE_CHECKLIST => Held::Tasks(tasks(&text)),
            FIELD_TYPE_RELATION => Held::Rows(list_of_texts(data)),
            FIELD_TYPE_PERSON => Held::People(list_of_texts(data)),
            FIELD_TYPE_MEDIA => Held::Files(file_names(data)),
            FIELD_TYPE_TIME => milliseconds(&text)
                .filter(|_| !text.trim().is_empty())
                .map_or(Held::Blank, Held::Length),
            FIELD_TYPE_URL => Held::Text(text.trim().to_string()),
            _ => Held::Text(text),
        }
    }

    fn converted(&self, field: &DatabaseField, cell: &Value, stored: i64) -> Held {
        let text = plain_text(&cell["data"]).unwrap_or_default();
        let options = || select_options(&field.option);
        match (stored, field.field_type) {
            (_, FIELD_TYPE_RICH_TEXT) => Held::Text(self.written_out(field, cell, stored)),
            (FIELD_TYPE_RICH_TEXT, FIELD_TYPE_NUMBER) => {
                number_read_from_text(&text, number_format(&field.option))
                    .map_or(Held::Blank, Held::Number)
            }
            (FIELD_TYPE_RICH_TEXT, FIELD_TYPE_DATE_TIME) => {
                self.clock.read(&text).map_or(Held::Blank, Held::Date)
            }
            (FIELD_TYPE_RICH_TEXT, FIELD_TYPE_CHECKBOX) => {
                Held::Check(matches!(text.to_lowercase().as_str(), "1" | "true" | "yes"))
            }
            (FIELD_TYPE_RICH_TEXT, FIELD_TYPE_URL) => Held::Text(text.trim().to_string()),
            (FIELD_TYPE_RICH_TEXT, FIELD_TYPE_CHECKLIST) => Held::Tasks(tasks_in_lines(&text)),
            (FIELD_TYPE_RICH_TEXT, FIELD_TYPE_TIME) => milliseconds(&text)
                .filter(|_| !text.trim().is_empty())
                .map_or(Held::Blank, Held::Length),
            (
                FIELD_TYPE_RICH_TEXT | FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT,
                FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT,
            ) => Held::Options(chosen_ids(&text, &options())),
            (FIELD_TYPE_CHECKBOX, FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT) => {
                named(&options(), if is_checked(&text) { "Yes" } else { "No" })
            }
            (FIELD_TYPE_CHECKLIST, FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT) => {
                let options = options();
                let done = tasks(&text).into_iter().filter(|(_, done)| *done);
                Held::Options(
                    done.filter_map(|(name, _)| options.iter().find(|o| o.name == name))
                        .map(|option| option.id.clone())
                        .collect(),
                )
            }
            (FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT, FIELD_TYPE_CHECKLIST) => {
                let known = select_options(option_by_type(field, stored));
                let chosen = chosen_ids(&text, &known);
                Held::Tasks(
                    known
                        .into_iter()
                        .map(|option| {
                            let done = chosen.contains(&option.id);
                            (option.name, done)
                        })
                        .collect(),
                )
            }
            (FIELD_TYPE_CREATED_TIME | FIELD_TYPE_LAST_EDITED_TIME, FIELD_TYPE_DATE_TIME) => {
                moment(&cell["data"]).map_or(Held::Blank, |start| {
                    Held::Date(DateValue::single(start, false))
                })
            }
            _ => Held::Blank,
        }
    }

    fn written_out(&self, field: &DatabaseField, cell: &Value, stored: i64) -> String {
        let data = &cell["data"];
        let text = plain_text(data).unwrap_or_default();
        let option = option_by_type(field, stored);
        match stored {
            FIELD_TYPE_NUMBER => number_format(option).write_text(text.trim()),
            FIELD_TYPE_DATE_TIME => match date_in(cell) {
                Held::Date(date) => (self.text_of_date)(&date, option),
                _ => String::new(),
            },
            FIELD_TYPE_CREATED_TIME | FIELD_TYPE_LAST_EDITED_TIME => moment(data)
                .map_or_else(String::new, |start| {
                    (self.text_of_date)(&DateValue::single(start, true), option)
                }),
            FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT => {
                let options = select_options(option);
                names_of(&options, &chosen_ids(&text, &options)).join(",")
            }
            FIELD_TYPE_CHECKBOX => if is_checked(&text) { "Yes" } else { "No" }.to_string(),
            FIELD_TYPE_CHECKLIST => text_of_tasks(&tasks(&text), "\n"),
            FIELD_TYPE_MEDIA => file_names(data).join(", "),
            FIELD_TYPE_RELATION | FIELD_TYPE_PERSON => String::new(),
            _ => text,
        }
    }
}

pub fn names_of(options: &[SelectOption], ids: &[String]) -> Vec<String> {
    ids.iter()
        .filter_map(|id| options.iter().find(|option| option.id == *id))
        .map(|option| option.name.clone())
        .collect()
}

pub fn text_of_tasks(tasks: &[(String, bool)], between: &str) -> String {
    tasks
        .iter()
        .map(|(name, done)| format!("[{}] {name}", if *done { "x" } else { " " }))
        .collect::<Vec<_>>()
        .join(between)
}

fn file_names(data: &Value) -> Vec<String> {
    let Some(files) = data.as_array() else {
        return Vec::new();
    };
    files
        .iter()
        .filter_map(|file| match file {
            Value::String(text) => serde_json::from_str::<Value>(text).ok(),
            other => Some(other.clone()),
        })
        .map(|file| {
            file.get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

fn date_in(cell: &Value) -> Held {
    let flag = |key: &str| cell.get(key) == Some(&Value::Bool(true));
    let Some(start) = moment(&cell["data"]) else {
        return Held::Blank;
    };
    let end = cell
        .get("end_timestamp")
        .filter(|_| flag("is_range"))
        .and_then(moment);
    Held::Date(DateValue {
        start,
        end,
        with_time: flag("include_time"),
    })
}

fn time_of(row: &Value, key: &str) -> Held {
    row.get(key)
        .and_then(moment)
        .filter(|moment| moment.0 > 0)
        .map_or(Held::Blank, |start| {
            Held::Date(DateValue::single(start, true))
        })
}

fn user_of(row: &Value, key: &str) -> Held {
    row.get(key)
        .and_then(plain_text)
        .filter(|uid| !uid.is_empty())
        .map_or(Held::Blank, Held::User)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(field_type: i64, options_by_type: Value, cell: Value) -> Held {
        let field = DatabaseField {
            id: "f".into(),
            name: "Field".into(),
            field_type,
            primary: false,
            option: options_by_type
                .get(field_type.to_string())
                .cloned()
                .unwrap_or_default(),
            options_by_type,
        };
        let clock = Clock::at(Moment(0), "UTC").expect("a clock");
        let reader = CellReader {
            clock: &clock,
            text_of_date: &|date, _| format!("day {}", date.start.seconds()),
        };
        reader.read(&field, &json!({"cells": {"f": cell}}))
    }

    fn choices() -> Value {
        let content = json!({"options": [{"id": "a", "name": "Red"}, {"id": "b", "name": "Yes"}]});
        json!({"3": {"content": content.to_string()}, "4": {"content": content.to_string()}})
    }

    #[test]
    fn a_cell_of_another_type_is_read_as_the_type_of_its_field() {
        let text = |data: &str| json!({"data": data, "field_type": 0});
        let cases = [
            (
                read(FIELD_TYPE_NUMBER, json!({}), text("about 12.5 kg")),
                Held::Number("12.5".into()),
            ),
            (
                read(
                    FIELD_TYPE_NUMBER,
                    json!({"1": {"format": 1}}),
                    text("$1,234.50"),
                ),
                Held::Number("1234.50".into()),
            ),
            (
                read(FIELD_TYPE_CHECKBOX, json!({}), text("Yes")),
                Held::Check(true),
            ),
            (
                read(FIELD_TYPE_MULTI_SELECT, choices(), text("Red, Blue")),
                Held::Options(vec!["a".into()]),
            ),
            (
                read(
                    FIELD_TYPE_SINGLE_SELECT,
                    choices(),
                    json!({"data": "Yes", "field_type": 5}),
                ),
                Held::Options(vec!["b".into()]),
            ),
            (
                read(
                    FIELD_TYPE_RICH_TEXT,
                    choices(),
                    json!({"data": "b,a", "field_type": 4}),
                ),
                Held::Text("Yes,Red".into()),
            ),
            (
                read(
                    FIELD_TYPE_RICH_TEXT,
                    json!({}),
                    json!({"data": "86400", "field_type": 2}),
                ),
                Held::Text("day 86400".into()),
            ),
            (
                read(
                    FIELD_TYPE_CHECKLIST,
                    choices(),
                    json!({"data": "a", "field_type": 3}),
                ),
                Held::Tasks(vec![("Red".into(), true), ("Yes".into(), false)]),
            ),
            (
                read(FIELD_TYPE_RELATION, json!({}), text("Apple")),
                Held::Blank,
            ),
        ];
        for (found, wanted) in cases {
            assert_eq!(found, wanted);
        }
    }

    #[test]
    fn a_cell_that_holds_nothing_is_blank() {
        for cell in [
            json!(null),
            json!({"field_type": 1}),
            json!({"data": "", "field_type": 1}),
        ] {
            assert_eq!(read(FIELD_TYPE_NUMBER, json!({}), cell), Held::Blank);
        }
    }
}
