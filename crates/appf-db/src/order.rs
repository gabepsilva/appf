use std::cmp::Ordering;

use appf_core::collab_edit::*;
use appf_core::collab_fields::DatabaseField;
use appf_core::{Error, Result};
use appf_formula::compare_for_sort;
use serde_json::Value;

use crate::book::{Answer, Meaning};
use crate::filter::{fields_at_the_start, no_such_field, refuse_two_with_one_name};
use crate::values::{number_in, text_in};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sort {
    pub field_id: String,
    pub descending: bool,
}

pub fn sort_in(fields: &[DatabaseField], text: &str) -> Result<Sort> {
    let found = fields_at_the_start(fields, text);
    refuse_two_with_one_name(&found)?;
    for (field, rest) in &found {
        let descending = match rest.trim().to_lowercase().as_str() {
            "" | "asc" | "ascending" => false,
            "desc" | "descending" => true,
            _ => continue,
        };
        return Ok(Sort {
            field_id: field.id.clone(),
            descending,
        });
    }
    Err(match found.first() {
        None => no_such_field(fields, text),
        Some((field, _)) => Error::Validation(format!(
            "{text:?} is not a sort. Write '{}' or '{} desc'.",
            field.name, field.name
        )),
    })
}

pub fn stored_sorts(fields: &[DatabaseField], sorts: &[Value]) -> Vec<Sort> {
    sorts
        .iter()
        .map(|sort| Sort {
            field_id: text_in(sort, "field_id").to_string(),
            descending: number_in(sort, "condition") == Some(1),
        })
        .filter(|sort| fields.iter().any(|field| field.id == sort.field_id))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Blank,
    Number(f64),
    Text(String),
}

fn shows_a_date_as_text(field: &DatabaseField) -> bool {
    field.field_type == FIELD_TYPE_ROLLUP
}

pub fn key_of(field: &DatabaseField, answer: &Answer) -> Key {
    match &answer.meaning {
        Meaning::List(_) | Meaning::Files(_) => Key::Blank,
        Meaning::Number(number) | Meaning::Tasks(number) => Key::Number(*number),
        Meaning::Check(flag) => Key::Number(f64::from(u8::from(*flag))),
        Meaning::Date(date) if !shows_a_date_as_text(field) => Key::Number(date.start.0 as f64),
        _ if field.field_type == FIELD_TYPE_NUMBER || answer.text.is_empty() => Key::Blank,
        _ => Key::Text(answer.text.clone()),
    }
}

fn compare(a: &Key, b: &Key, descending: bool) -> Ordering {
    let order = match (a, b) {
        (Key::Blank, Key::Blank) => return Ordering::Equal,
        (Key::Blank, _) => return Ordering::Greater,
        (_, Key::Blank) => return Ordering::Less,
        (Key::Number(a), Key::Number(b)) => a.total_cmp(b),
        (Key::Text(a), Key::Text(b)) => compare_for_sort(a, b),
        (Key::Number(_), Key::Text(_)) => Ordering::Less,
        (Key::Text(_), Key::Number(_)) => Ordering::Greater,
    };
    if descending {
        order.reverse()
    } else {
        order
    }
}

pub fn in_order(rows: Vec<String>, sorts: &[Sort], keys: &dyn Fn(&str) -> Vec<Key>) -> Vec<String> {
    let mut keyed: Vec<(Vec<Key>, String)> = rows.into_iter().map(|id| (keys(&id), id)).collect();
    keyed.sort_by(|(a, _), (b, _)| {
        sorts
            .iter()
            .zip(a.iter().zip(b))
            .map(|(sort, (a, b))| compare(a, b, sort.descending))
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal)
    });
    keyed.into_iter().map(|(_, id)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn field(id: &str, name: &str) -> DatabaseField {
        DatabaseField {
            id: id.into(),
            name: name.into(),
            field_type: FIELD_TYPE_RICH_TEXT,
            primary: false,
            option: json!({}),
            options_by_type: json!({}),
        }
    }

    #[test]
    fn a_sort_is_a_field_and_a_direction() {
        let fields = [field("a", "Price"), field("b", "Price desc")];
        let read = |text: &str| sort_in(&fields, text).map(|sort| (sort.field_id, sort.descending));
        assert_eq!(read("price").expect("a sort"), ("a".into(), false));
        assert_eq!(
            read("Price descending").expect("a sort"),
            ("a".into(), true)
        );
        assert_eq!(read("Price desc").expect("a sort"), ("b".into(), false));
        assert_eq!(read("\"Price\" desc").expect("a sort"), ("a".into(), true));
        assert!(read("Price up").is_err());
        assert!(read("Colour").is_err());
    }

    #[test]
    fn blank_cells_come_last_both_ways_and_equal_rows_keep_their_place() {
        let keys = |id: &str| {
            vec![match id {
                "ten" => Key::Text("Item 10".into()),
                "two" => Key::Text("item 2".into()),
                "again" => Key::Text("Item 2".into()),
                _ => Key::Blank,
            }]
        };
        let sorted = |descending| {
            let rows = ["none", "ten", "two", "again"].map(String::from).to_vec();
            let sort = Sort {
                field_id: "a".into(),
                descending,
            };
            in_order(rows, &[sort], &keys)
        };
        assert_eq!(sorted(false), ["two", "again", "ten", "none"]);
        assert_eq!(sorted(true), ["ten", "two", "again", "none"]);
    }
}
