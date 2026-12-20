use std::collections::HashMap;

use appf_core::collab_edit::*;
use appf_core::collab_fields::{DatabaseField, FIELD_DATE_STYLE_KEYS, FIELD_TIME_STYLE_KEYS};
use appf_core::output::str_field;
use appf_core::{Ctx, Result};
use appf_formula::{NumberFormat, TimeStyle};
use serde_json::{json, Value};

use crate::book::formula_with_names;
use crate::cmds::{fetch_fields, items};
use crate::held::{number_format, select_options, stored_content};
use crate::kinds::{
    choice_name, display_color_name, CALCULATIONS, DATE_STYLES, LANGUAGES, ROLLUP_DISPLAYS,
};
use crate::rollup::{counts_options, Calculation};
use crate::values::{first_number_in, formula_source, number_in, text_in};

fn fields_in(raw_fields: &Value) -> Vec<DatabaseField> {
    items(raw_fields)
        .iter()
        .map(|field| DatabaseField {
            id: str_field(field, "id", "").to_string(),
            name: str_field(field, "name", "").to_string(),
            field_type: field
                .get("field_type_id")
                .and_then(Value::as_i64)
                .unwrap_or(-1),
            primary: field.get("is_primary") == Some(&json!(true)),
            option: field.get("type_option").cloned().unwrap_or(Value::Null),
            options_by_type: Value::Null,
        })
        .collect()
}

fn related_through<'f>(
    fields: &'f [DatabaseField],
    rollup: &DatabaseField,
) -> Option<&'f DatabaseField> {
    let relation = text_in(&rollup.option, "relation_field_id");
    fields.iter().find(|field| field.id == relation)
}

async fn related_fields(
    ctx: &Ctx,
    ws: &str,
    fields: &[DatabaseField],
) -> Result<HashMap<String, DatabaseField>> {
    let mut asked: Vec<&str> = Vec::new();
    let mut found = HashMap::new();
    for rollup in fields.iter().filter(|f| f.field_type == FIELD_TYPE_ROLLUP) {
        let Some(relation) = related_through(fields, rollup) else {
            continue;
        };
        let db = text_in(&relation.option, "database_id");
        if db.is_empty() || asked.contains(&db) {
            continue;
        }
        asked.push(db);
        let Ok((raw, _)) = fetch_fields(ctx, ws, db).await else {
            continue;
        };
        for field in fields_in(&raw) {
            found.insert(field.id.clone(), field);
        }
    }
    Ok(found)
}

fn date_and_time_formats(option: &Value) -> String {
    let date = first_number_in(option, FIELD_DATE_STYLE_KEYS)
        .map(|style| choice_name(&DATE_STYLES, style));
    let time = first_number_in(option, FIELD_TIME_STYLE_KEYS)
        .and_then(TimeStyle::from_id)
        .map(|style| match style {
            TimeStyle::TwelveHours => "12-hour".to_string(),
            TimeStyle::TwentyFourHours => "24-hour".to_string(),
        });
    let stored: Vec<String> = date.into_iter().chain(time).collect();
    stored.join(", ")
}

fn counted_options(option: &Value, target: Option<&DatabaseField>) -> String {
    let calculation = Calculation::of(option);
    if !counts_options(calculation.id) || calculation.counted_options.is_empty() {
        return String::new();
    }
    let known = target.map_or_else(Vec::new, |field| select_options(&field.option));
    let names: Vec<&str> = calculation
        .counted_options
        .iter()
        .map(|id| {
            let option = known.iter().find(|option| option.id == *id);
            option.map_or(id.as_str(), |option| option.name.as_str())
        })
        .collect();
    format!(" ({})", names.join(", "))
}

fn look_of(option: &Value) -> String {
    let look = match number_in(option, "__rollup_show_as_type__") {
        Some(id @ (1 | 2)) => choice_name(&ROLLUP_DISPLAYS, id),
        _ => return String::new(),
    };
    match text_in(option, "__rollup_show_as_color__") {
        "" => format!(", shown as a {look}"),
        color => format!(", shown as a {look} in {}", display_color_name(color)),
    }
}

fn settings_of(
    fields: &[DatabaseField],
    field: &DatabaseField,
    related: &HashMap<String, DatabaseField>,
) -> String {
    let option = &field.option;
    let format = || {
        let format = number_format(option);
        if format.id() == NumberFormat::PLAIN.id() {
            String::new()
        } else {
            format.name().to_string()
        }
    };
    match field.field_type {
        FIELD_TYPE_NUMBER => format(),
        FIELD_TYPE_FORMULA => {
            let formula = formula_with_names(fields, &formula_source(option));
            match format() {
                format if format.is_empty() => formula,
                format => format!("{formula} ({format})"),
            }
        }
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT => {
            let names: Vec<String> = select_options(option)
                .into_iter()
                .map(|option| option.name)
                .collect();
            names.join(", ")
        }
        FIELD_TYPE_RELATION => {
            let to = match text_in(option, "database_id") {
                "" => "to no database yet".into(),
                db if option.get("is_two_way") == Some(&json!(true)) => {
                    format!("to database {db}, two-way")
                }
                db => format!("to database {db}"),
            };
            match number_in(option, "source_limit") {
                Some(crate::setup::ONE_ONLY) => format!("{to}, one row only"),
                _ => to,
            }
        }
        FIELD_TYPE_ROLLUP => {
            let target = text_in(option, "target_field_id");
            let counted = counted_options(option, related.get(target));
            let target = related
                .get(target)
                .map_or(target, |field| field.name.as_str());
            let through = related_through(fields, field).map_or("?", |field| field.name.as_str());
            match number_in(option, "show_as") {
                Some(1) => format!("list of {target} through {through}"),
                Some(2) => format!("unique list of {target} through {through}"),
                _ => {
                    let calculation = number_in(option, "calculation_type")
                        .unwrap_or(appf_core::collab_fields::COUNT_OF_A_ROLLUP);
                    let calculation = choice_name(&CALCULATIONS, calculation);
                    let look = look_of(option);
                    if target.is_empty() {
                        format!("{calculation} through {through}{look}")
                    } else {
                        format!("{calculation} of {target}{counted} through {through}{look}")
                    }
                }
            }
        }
        FIELD_TYPE_TRANSLATE => {
            let language = number_in(option, "language").unwrap_or(1);
            format!("to {}", choice_name(&LANGUAGES, language))
        }
        FIELD_TYPE_DATE_TIME | FIELD_TYPE_LAST_EDITED_TIME | FIELD_TYPE_CREATED_TIME => {
            date_and_time_formats(option)
        }
        FIELD_TYPE_MEDIA => {
            match stored_content(option).get("hide_file_names") == Some(&json!(true)) {
                true => "file names hidden".into(),
                false => "file names shown".into(),
            }
        }
        _ => String::new(),
    }
}

pub async fn settings(ctx: &Ctx, ws: &str, raw_fields: &Value) -> Result<Vec<String>> {
    let fields = fields_in(raw_fields);
    let related = related_fields(ctx, ws, &fields).await?;
    Ok(fields
        .iter()
        .map(|field| settings_of(&fields, field, &related))
        .collect())
}

pub fn with_readable_formulas(raw_fields: Value) -> Value {
    let fields = fields_in(&raw_fields);
    let Value::Array(mut listed) = raw_fields else {
        return raw_fields;
    };
    for (raw, field) in listed.iter_mut().zip(&fields) {
        if field.field_type != FIELD_TYPE_FORMULA {
            continue;
        }
        if let Some(entries) = raw.as_object_mut() {
            let formula = formula_with_names(&fields, &formula_source(&field.option));
            entries.insert("formula".into(), json!(formula));
        }
    }
    Value::Array(listed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(id: &str, name: &str, field_type: i64, option: Value) -> DatabaseField {
        DatabaseField {
            id: id.into(),
            name: name.into(),
            field_type,
            primary: false,
            option,
            options_by_type: Value::Null,
        }
    }

    fn shown(field_type: i64, option: Value) -> String {
        let field = field("F1", "Field", field_type, option);
        settings_of(std::slice::from_ref(&field), &field, &HashMap::new())
    }

    #[test]
    fn a_date_field_shows_its_date_and_time_format() {
        for field_type in [
            FIELD_TYPE_DATE_TIME,
            FIELD_TYPE_CREATED_TIME,
            FIELD_TYPE_LAST_EDITED_TIME,
        ] {
            assert_eq!(
                shown(
                    field_type,
                    json!({"date_format_v2": 3, "time_format_v2": 1})
                ),
                "friendly, 24-hour"
            );
            assert_eq!(
                shown(field_type, json!({"date_format": 2, "time_format": 0})),
                "iso, 12-hour"
            );
            assert_eq!(
                shown(field_type, json!({"date_format_v2": 4})),
                "day-month-year"
            );
            assert_eq!(shown(field_type, json!({"include_time": true})), "");
        }
    }

    #[test]
    fn a_media_field_shows_whether_the_names_of_its_files_show() {
        let content = |hidden: bool| json!({"hide_file_names": hidden});
        assert_eq!(
            shown(FIELD_TYPE_MEDIA, json!({"content": content(false)})),
            "file names shown"
        );
        assert_eq!(
            shown(
                FIELD_TYPE_MEDIA,
                json!({"content": content(true).to_string()})
            ),
            "file names hidden"
        );
        assert_eq!(shown(FIELD_TYPE_MEDIA, json!({})), "file names shown");
    }

    fn rollup(calculation: i64, condition: &str) -> String {
        let relation = field(
            "F2",
            "Items",
            FIELD_TYPE_RELATION,
            json!({"database_id": "other"}),
        );
        let rollup = field(
            "F3",
            "Count",
            FIELD_TYPE_ROLLUP,
            json!({
                "relation_field_id": "F2", "target_field_id": "T1", "show_as": 0,
                "calculation_type": calculation, "condition_value": condition,
            }),
        );
        let options = json!({"options": [
            {"id": "aaaa", "name": "Red"}, {"id": "bbbb", "name": "Green"},
        ]});
        let target = field(
            "T1",
            "Type",
            FIELD_TYPE_SINGLE_SELECT,
            json!({"content": options.to_string()}),
        );
        let related = HashMap::from([(target.id.clone(), target)]);
        settings_of(&[relation, rollup.clone()], &rollup, &related)
    }

    #[test]
    fn a_rollup_that_counts_options_names_them() {
        assert_eq!(
            rollup(18, "aaaa"),
            "count-value of Type (Red) through Items"
        );
        assert_eq!(
            rollup(21, "[\"aaaa\",\"bbbb\"]"),
            "percent-value of Type (Red, Green) through Items"
        );
        assert_eq!(
            rollup(18, "gone"),
            "count-value of Type (gone) through Items"
        );
    }

    #[test]
    fn a_rollup_shown_as_a_bar_or_a_ring_says_so_with_its_color() {
        let look = |id: i64, color: &str| {
            look_of(&json!({"__rollup_show_as_type__": id, "__rollup_show_as_color__": color}))
        };
        assert_eq!(look(0, "text-color-8"), "");
        assert_eq!(look(1, ""), ", shown as a bar");
        assert_eq!(look(2, "text-color-8"), ", shown as a ring in grass");
        assert_eq!(look_of(&json!({})), "");
    }

    #[test]
    fn a_relation_limited_to_one_row_says_so() {
        let relation = |limit: i64| {
            let option = json!({"database_id": "db", "is_two_way": true, "source_limit": limit});
            shown(FIELD_TYPE_RELATION, option)
        };
        assert_eq!(relation(0), "to database db, two-way");
        assert_eq!(relation(1), "to database db, two-way, one row only");
    }

    #[test]
    fn a_rollup_that_counts_no_options_names_none() {
        assert_eq!(rollup(5, ""), "count of Type through Items");
        assert_eq!(rollup(5, "aaaa"), "count of Type through Items");
    }
}
