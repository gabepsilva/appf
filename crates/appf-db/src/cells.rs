//! Parsing and showing cell values. No network here.

use appf_core::collab_edit::{
    CellField, FIELD_TYPE_CHECKBOX, FIELD_TYPE_CHECKLIST, FIELD_TYPE_MULTI_SELECT,
};
use appf_core::{Error, Result};
use serde_json::{json, Value};

/// Split `Field name=value` at the first `=`.
pub fn parse_cell_arg(arg: &str) -> Result<(String, String)> {
    match arg.split_once('=') {
        Some((key, value)) if !key.trim().is_empty() => Ok((key.trim().to_string(), value.to_string())),
        _ => Err(Error::Validation(format!(
            "'{arg}' is not a cell. Write it as 'Field name=value'."
        ))),
    }
}

/// Turn the text after `=` into the JSON value the field type takes.
pub fn cell_value(field: &CellField, raw: &str) -> Result<Value> {
    let trimmed = raw.trim();
    let is_json = trimmed.starts_with('[') || trimmed.starts_with('{');
    Ok(match field.field_type {
        FIELD_TYPE_CHECKBOX => match trimmed.to_lowercase().as_str() {
            "true" | "yes" | "1" | "x" | "checked" => json!(true),
            "false" | "no" | "0" | "" | "unchecked" => json!(false),
            _ => {
                return Err(Error::Validation(format!(
                    "Field {:?} is a checkbox: use true or false, not {raw:?}.",
                    field.name
                )))
            }
        },
        FIELD_TYPE_MULTI_SELECT | FIELD_TYPE_CHECKLIST if is_json => serde_json::from_str(trimmed)
            .map_err(|e| Error::Validation(format!("Field {:?}: bad JSON ({e}).", field.name)))?,
        FIELD_TYPE_MULTI_SELECT | FIELD_TYPE_CHECKLIST => Value::Array(
            trimmed
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| json!(s))
                .collect(),
        ),
        // A date may be given as {"start": ..., "end": ...}.
        2 if trimmed.starts_with('{') => serde_json::from_str(trimmed)
            .map_err(|e| Error::Validation(format!("Field {:?}: bad JSON ({e}).", field.name)))?,
        _ => Value::String(raw.to_string()),
    })
}

/// The REST `/fields` answer of this server names the type in `field_type`
/// (a word) and `field_type_id` (a number), and keeps the options in
/// `type_option`. The core's `parse_fields` wants the older shape; this
/// rewrites the list so it reads both.
pub fn normalize_fields(data: &Value) -> Value {
    let Some(items) = data.as_array() else {
        return Value::Array(Vec::new());
    };
    let fixed = items
        .iter()
        .map(|item| {
            let mut item = item.clone();
            if let Some(map) = item.as_object_mut() {
                if let Some(id) = map.get("field_type_id").cloned() {
                    map.insert("field_type".into(), id);
                }
                if !map.contains_key("type_option_data") {
                    if let Some(option) = map.get("type_option").cloned() {
                        map.insert("type_option_data".into(), option);
                    }
                }
            }
            item
        })
        .collect();
    Value::Array(fixed)
}

/// Cut a value to `max` characters, adding `…` when it was longer.
pub fn short(text: &str, max: usize) -> String {
    let flat: String = text.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    if flat.chars().count() <= max {
        flat
    } else {
        let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

/// A cell as one line of text.
pub fn display_cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => items.iter().map(display_cell).collect::<Vec<_>>().join(", "),
        // A date cell: show the start (and the end of a range) as the server prints them.
        Value::Object(map) if map.contains_key("start") => {
            let pick = |datetime: &str, date: &str, raw: &str| {
                [datetime, date, raw]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()))
                    .map(str::to_string)
            };
            let start = pick("pretty_start_datetime", "pretty_start_date", "start").unwrap_or_default();
            match pick("pretty_end_datetime", "pretty_end_date", "end") {
                Some(end) if !start.is_empty() => format!("{start} -> {end}"),
                _ => start,
            }
        }
        Value::Object(_) => value.to_string(),
    }
}
