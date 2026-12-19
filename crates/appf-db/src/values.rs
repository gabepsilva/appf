use appf_core::collab_edit::*;
use appf_core::collab_fields::DatabaseField;
use appf_formula::{Content, Kind};
use serde_json::Value;

pub fn formula_source(option: &Value) -> String {
    option
        .get("expression")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub fn number_in(option: &Value, key: &str) -> Option<i64> {
    let value = option.get(key)?;
    value
        .as_f64()
        .map(|n| n as i64)
        .or_else(|| value.as_str()?.trim().parse().ok())
}

pub fn first_number_in(option: &Value, keys: [&str; 2]) -> Option<i64> {
    keys.into_iter().find_map(|key| number_in(option, key))
}

pub fn text_in<'v>(option: &'v Value, key: &str) -> &'v str {
    option.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn texts() -> Kind {
    Kind::list_of(Kind::Text)
}

pub fn content_of(field: &DatabaseField) -> Content {
    Content::Plain(match field.field_type {
        FIELD_TYPE_FORMULA => return Content::Formula(formula_source(&field.option)),
        FIELD_TYPE_NUMBER | FIELD_TYPE_CHECKLIST | FIELD_TYPE_TIME => Kind::Number,
        FIELD_TYPE_CHECKBOX => Kind::Boolean,
        FIELD_TYPE_DATE_TIME | FIELD_TYPE_CREATED_TIME | FIELD_TYPE_LAST_EDITED_TIME => Kind::Date,
        FIELD_TYPE_MULTI_SELECT
        | FIELD_TYPE_PERSON
        | FIELD_TYPE_CREATED_BY
        | FIELD_TYPE_LAST_EDITED_BY
        | FIELD_TYPE_RELATION
        | FIELD_TYPE_MEDIA => texts(),
        FIELD_TYPE_ROLLUP => match number_in(&field.option, "show_as").unwrap_or(0) {
            1 | 2 => texts(),
            _ if rollup_is_a_number(&field.option) => Kind::Number,
            _ => Kind::Text,
        },
        FIELD_TYPE_RICH_TEXT
        | FIELD_TYPE_URL
        | FIELD_TYPE_SINGLE_SELECT
        | FIELD_TYPE_SUMMARY
        | FIELD_TYPE_TRANSLATE => Kind::Text,
        _ => Kind::Unknown,
    })
}

pub fn rollup_is_a_number(option: &Value) -> bool {
    let calculation = number_in(option, "calculation_type")
        .unwrap_or(appf_core::collab_fields::COUNT_OF_A_ROLLUP);
    !matches!(calculation, 8..=10)
}

pub fn cell_field(field: &DatabaseField) -> CellField {
    CellField {
        id: field.id.clone(),
        name: field.name.clone(),
        field_type: field.field_type,
        content: field.option.get("content").cloned().unwrap_or(Value::Null),
    }
}
