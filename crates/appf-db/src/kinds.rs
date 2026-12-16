use appf_core::collab_edit::*;
use appf_core::{Error, Result};

const KINDS: [(i64, &str, &[&str]); 20] = [
    (
        FIELD_TYPE_RICH_TEXT,
        "text",
        &["richtext", "rich_text", "rich-text"],
    ),
    (FIELD_TYPE_NUMBER, "number", &[]),
    (
        FIELD_TYPE_DATE_TIME,
        "date",
        &["datetime", "date_time", "date-time"],
    ),
    (
        FIELD_TYPE_SINGLE_SELECT,
        "select",
        &["singleselect", "single_select", "single-select"],
    ),
    (
        FIELD_TYPE_MULTI_SELECT,
        "multiselect",
        &["multi_select", "multi-select", "multi"],
    ),
    (FIELD_TYPE_CHECKBOX, "checkbox", &[]),
    (FIELD_TYPE_URL, "url", &[]),
    (FIELD_TYPE_CHECKLIST, "checklist", &[]),
    (
        FIELD_TYPE_LAST_EDITED_TIME,
        "edited-time",
        &["lasteditedtime", "last_edited_time", "last-edited-time"],
    ),
    (
        FIELD_TYPE_CREATED_TIME,
        "created-time",
        &["createdtime", "created_time"],
    ),
    (FIELD_TYPE_RELATION, "relation", &[]),
    (FIELD_TYPE_SUMMARY, "summary", &["ai-summary", "ai_summary"]),
    (
        FIELD_TYPE_TRANSLATE,
        "translate",
        &["ai-translate", "ai_translate"],
    ),
    (FIELD_TYPE_TIME, "time", &[]),
    (FIELD_TYPE_MEDIA, "media", &["files"]),
    (FIELD_TYPE_PERSON, "person", &["people"]),
    (FIELD_TYPE_ROLLUP, "rollup", &[]),
    (
        FIELD_TYPE_CREATED_BY,
        "created-by",
        &["createdby", "created_by"],
    ),
    (
        FIELD_TYPE_LAST_EDITED_BY,
        "edited-by",
        &["lasteditedby", "last_edited_by", "last-edited-by"],
    ),
    (FIELD_TYPE_FORMULA, "formula", &[]),
];

pub fn field_type_id(text: &str) -> Result<i64> {
    let wanted = text.trim().to_lowercase();
    KINDS
        .iter()
        .find(|(id, name, others)| {
            *name == wanted || others.contains(&wanted.as_str()) || id.to_string() == wanted
        })
        .map(|(id, _, _)| *id)
        .ok_or_else(|| {
            let names: Vec<&str> = KINDS.iter().map(|(_, name, _)| *name).collect();
            Error::Validation(format!(
                "Unknown field type {text:?}. Use {} (or 0 to 19).",
                names.join(", ")
            ))
        })
}

pub fn field_type_name(id: i64) -> String {
    KINDS
        .iter()
        .find(|(known, _, _)| *known == id)
        .map_or_else(|| format!("type {id}"), |(_, name, _)| (*name).to_string())
}

pub const CALCULATIONS: [(i64, &str); 22] = [
    (0, "average"),
    (1, "max"),
    (2, "median"),
    (3, "min"),
    (4, "sum"),
    (5, "count"),
    (6, "count-empty"),
    (7, "count-filled"),
    (8, "earliest"),
    (9, "latest"),
    (10, "date-range"),
    (11, "range"),
    (12, "mode"),
    (13, "count-checked"),
    (14, "count-unchecked"),
    (15, "percent-empty"),
    (16, "percent-filled"),
    (17, "count-unique"),
    (18, "count-value"),
    (19, "percent-checked"),
    (20, "percent-unchecked"),
    (21, "percent-value"),
];

pub const LANGUAGES: [(i64, &str); 9] = [
    (0, "traditional-chinese"),
    (1, "english"),
    (2, "french"),
    (3, "german"),
    (4, "hindi"),
    (5, "spanish"),
    (6, "portuguese"),
    (7, "arabic"),
    (8, "simplified-chinese"),
];

pub const DATE_STYLES: [(i64, &str); 5] = [
    (0, "month-day-year"),
    (1, "year-month-day"),
    (2, "iso"),
    (3, "friendly"),
    (4, "day-month-year"),
];

pub fn choice(list: &[(i64, &str)], what: &str, text: &str) -> Result<i64> {
    let wanted = text.trim().to_lowercase().replace(['_', ' '], "-");
    list.iter()
        .find(|(_, name)| *name == wanted)
        .map(|(id, _)| *id)
        .ok_or_else(|| {
            let names: Vec<&str> = list.iter().map(|(_, name)| *name).collect();
            Error::Validation(format!(
                "Unknown {what} {text:?}. Use {}.",
                names.join(", ")
            ))
        })
}

pub fn choice_name(list: &[(i64, &str)], id: i64) -> String {
    list.iter()
        .find(|(known, _)| *known == id)
        .map_or_else(|| id.to_string(), |(_, name)| (*name).to_string())
}
