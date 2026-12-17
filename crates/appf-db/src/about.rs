use std::collections::HashMap;

use appf_core::collab_edit::*;
use appf_core::collab_fields::DatabaseField;
use appf_core::output::str_field;
use appf_core::{Ctx, Result};
use appf_formula::NumberFormat;
use serde_json::{json, Value};

use crate::book::formula_with_names;
use crate::cmds::{fetch_fields, items};
use crate::held::{number_format, select_options};
use crate::kinds::{choice_name, CALCULATIONS, LANGUAGES};
use crate::values::{formula_source, number_in, text_in};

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

async fn names_of_related_fields(
    ctx: &Ctx,
    ws: &str,
    fields: &[DatabaseField],
) -> Result<HashMap<String, String>> {
    let mut asked: Vec<&str> = Vec::new();
    let mut names = HashMap::new();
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
            names.insert(field.id, field.name);
        }
    }
    Ok(names)
}

fn settings_of(
    fields: &[DatabaseField],
    field: &DatabaseField,
    related: &HashMap<String, String>,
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
        FIELD_TYPE_RELATION => match text_in(option, "database_id") {
            "" => "to no database yet".into(),
            db if option.get("is_two_way") == Some(&json!(true)) => {
                format!("to database {db}, two-way")
            }
            db => format!("to database {db}"),
        },
        FIELD_TYPE_ROLLUP => {
            let target = text_in(option, "target_field_id");
            let target = related.get(target).map_or(target, String::as_str);
            let through = related_through(fields, field).map_or("?", |field| field.name.as_str());
            match number_in(option, "show_as") {
                Some(1) => format!("list of {target} through {through}"),
                Some(2) => format!("unique list of {target} through {through}"),
                _ => {
                    let calculation = number_in(option, "calculation_type")
                        .unwrap_or(appf_core::collab_fields::COUNT_OF_A_ROLLUP);
                    let calculation = choice_name(&CALCULATIONS, calculation);
                    if target.is_empty() {
                        format!("{calculation} through {through}")
                    } else {
                        format!("{calculation} of {target} through {through}")
                    }
                }
            }
        }
        FIELD_TYPE_TRANSLATE => {
            let language = number_in(option, "language").unwrap_or(1);
            format!("to {}", choice_name(&LANGUAGES, language))
        }
        _ => String::new(),
    }
}

pub async fn settings(ctx: &Ctx, ws: &str, raw_fields: &Value) -> Result<Vec<String>> {
    let fields = fields_in(raw_fields);
    let related = names_of_related_fields(ctx, ws, &fields).await?;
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
