use appf_core::collab_edit::{
    encode_cell, field_for, CellField, FIELD_TYPE_CHECKBOX, FIELD_TYPE_DATE_TIME,
    FIELD_TYPE_MULTI_SELECT, FIELD_TYPE_NUMBER, FIELD_TYPE_RICH_TEXT, FIELD_TYPE_SINGLE_SELECT,
    FIELD_TYPE_URL,
};
use appf_core::collab_fields::DatabaseField;
use appf_core::collab_rows::row_document_id;
use appf_core::output::{print_json, term_safe_line};
use appf_core::{Ctx, Error, Result};
use clap::Args;
use serde_json::{json, Value};

use crate::cells::{cell_value, parse_cell_arg};
use crate::cmds::resolve_database;
use crate::kinds::field_type_name;
use crate::open::OpenDatabase;
use crate::template_store::{id_of, write_default, write_records, Registry};
use crate::templates::{has_page, pick_template, read_templates, DB_HELP, TEMPLATE_HELP};
use crate::values::cell_field;

#[derive(Debug, Args)]
pub struct AddArgs {
    #[arg(help = DB_HELP)]
    pub db: String,
    #[arg(
        help = "The name of the template. It is also the primary cell of the template, so a row made from it starts with this title"
    )]
    pub name: String,
    #[arg(
        long = "cell",
        value_name = "FIELD=VALUE",
        allow_hyphen_values = true,
        help = "A cell the template fills, as 'Field name=value' (or 'field id=value'); repeat for more cells. \
                Text, URL and number fields take their text. Select fields: the name or id of an option, a,b for more. \
                Checkbox: true or false. Date: a day, 2026-12-24. Other fields are set in the web app"
    )]
    pub cell: Vec<String>,
    #[arg(long, help = "Make it the default template, as Set as default does")]
    pub default: bool,
}

#[derive(Debug, Args)]
pub struct DefaultArgs {
    #[arg(help = DB_HELP)]
    pub db: String,
    #[arg(
        required_unless_present = "clear",
        conflicts_with = "clear",
        help = TEMPLATE_HELP
    )]
    pub template: Option<String>,
    #[arg(long, help = "Have no default template, as Clear default does")]
    pub clear: bool,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or_default()
}

fn kind_of(field: &CellField) -> Result<&'static str> {
    Ok(match field.field_type {
        FIELD_TYPE_RICH_TEXT => "text",
        FIELD_TYPE_URL => "url",
        FIELD_TYPE_NUMBER => "number",
        FIELD_TYPE_CHECKBOX => "checkbox",
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT => "select",
        FIELD_TYPE_DATE_TIME => "date_time",
        other => {
            return Err(Error::Validation(format!(
                "Field {:?} is a {} field, and appf cannot put its cell in a template yet. Nothing was written. \
                 Set it in the web app: Edit, in the menu of the template.",
                field.name,
                field_type_name(other)
            )))
        }
    })
}

pub fn template_cell(field: &CellField, raw: &str) -> Result<Value> {
    let kind = kind_of(field)?;
    let given = cell_value(field, raw)?;
    let entries = encode_cell(field, &given, None)
        .map_err(|e| Error::Validation(format!("{e}. Nothing was written.")))?;
    let data = entries
        .get("data")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let is = |key: &str| entries.get(key).and_then(Value::as_bool) == Some(true);
    let value = match kind {
        "checkbox" => json!(data == "Yes"),
        _ if data.is_empty() => {
            return Err(Error::Validation(format!(
                "Field {:?}: a cell of a template needs a value. Leave the cell out to keep it empty. \
                 Nothing was written.",
                field.name
            )))
        }
        "select" => json!(data.split(',').collect::<Vec<_>>()),
        "date_time" if is("is_range") || is("include_time") => {
            return Err(Error::Validation(format!(
                "Field {:?}: a template keeps one day of a date, without a time or an end, as in the web app. \
                 Write it as 2026-12-24. Nothing was written.",
                field.name
            )))
        }
        "date_time" => json!(data.parse::<i64>().map_err(|e| {
            Error::Other(format!(
                "Field {:?}: the date is not a number of seconds ({e}).",
                field.name
            ))
        })?),
        _ => json!(data),
    };
    Ok(json!({"field_id": field.id, "type": kind, "value": value}))
}

fn primary_of(fields: &[DatabaseField]) -> Option<&DatabaseField> {
    fields.iter().find(|field| field.primary)
}

pub fn given_cells(fields: &[DatabaseField], args: &[String]) -> Result<Vec<Value>> {
    let known: Vec<CellField> = fields.iter().map(cell_field).collect();
    let primary = primary_of(fields);
    let mut cells: Vec<Value> = Vec::new();
    for arg in args {
        let (key, raw) = parse_cell_arg(arg)?;
        let field = field_for(&known, &key)?;
        if primary.is_some_and(|primary| primary.id == field.id) {
            return Err(Error::Validation(format!(
                "Field {:?} is the primary field, and the primary cell of a template is its name, as in the web app. \
                 Give it as the name of the template. Nothing was written.",
                field.name
            )));
        }
        let cell = template_cell(field, &raw)?;
        cells.retain(|earlier| earlier["field_id"] != cell["field_id"]);
        cells.push(cell);
    }
    Ok(cells)
}

fn cells_with_title(cells: Option<&Value>, primary: Option<&str>, name: &str) -> Vec<Value> {
    let mut listed: Vec<Value> = match cells {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(by_field)) => by_field
            .iter()
            .filter_map(|(field, value)| {
                let text = value.as_str()?;
                Some(json!({"field_id": field, "type": "legacy", "value": text}))
            })
            .collect(),
        _ => Vec::new(),
    };
    let Some(primary) = primary else {
        return listed;
    };
    let title = json!({"field_id": primary, "type": "text", "value": name});
    match listed.iter_mut().find(|cell| cell["field_id"] == primary) {
        Some(cell) => *cell = title,
        None => listed.insert(0, title),
    }
    listed
}

pub fn new_record(
    id: &str,
    name: &str,
    primary: Option<&str>,
    cells: Vec<Value>,
    now_ms: i64,
) -> Value {
    json!({
        "template_id": id,
        "name": name,
        "doc_view_id": row_document_id(id),
        "doc_data": [],
        "is_document_empty": true,
        "embedded_databases": [],
        "default_cells": cells_with_title(Some(&Value::Array(cells)), primary, name),
        "icon": "",
        "cover": "",
        "created_at_ms": now_ms,
        "updated_at_ms": now_ms,
    })
}

pub fn copy_record(source: &Value, id: &str, primary: Option<&str>, now_ms: i64) -> Result<Value> {
    let source_name = source
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if has_page(source) {
        return Err(Error::Validation(format!(
            "Template {:?} has a page, and appf cannot copy the page of a template yet. Nothing was written. \
             Duplicate it in the web app: Duplicate, in the menu of the template.",
            term_safe_line(source_name)
        )));
    }
    let name = format!("{source_name} (Copy)");
    let mut copy = source.clone();
    let cells = cells_with_title(source.get("default_cells"), primary, &name);
    let changed = new_record(id, &name, None, cells, now_ms);
    if let (Some(copy), Value::Object(changed)) = (copy.as_object_mut(), changed) {
        for (key, value) in changed {
            if !matches!(key.as_str(), "icon" | "cover") || !copy.contains_key(&key) {
                copy.insert(key, value);
            }
        }
    }
    Ok(copy)
}

pub fn renamed_record(record: &Value, name: &str, primary: Option<&str>, now_ms: i64) -> Value {
    let mut renamed = record.clone();
    let cells = cells_with_title(record.get("default_cells"), primary, name);
    renamed["name"] = json!(name);
    renamed["default_cells"] = json!(cells);
    renamed["updated_at_ms"] = json!(now_ms);
    renamed
}

pub fn with_copy_after(mut records: Vec<Value>, source_id: &str, copy: Value) -> Vec<Value> {
    let after = records
        .iter()
        .position(|record| id_of(record) == source_id)
        .map_or(records.len(), |index| index + 1);
    records.insert(after, copy);
    records
}

fn valid_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::Validation(
            "A template needs a name. Nothing was written.".into(),
        ));
    }
    Ok(name)
}

fn record_of<'r>(records: &'r [Value], id: &str) -> Result<&'r Value> {
    records
        .iter()
        .find(|record| id_of(record) == id)
        .ok_or_else(|| Error::Other(format!("Template {id} is no longer in the database.")))
}

struct Templates<'a> {
    open: OpenDatabase<'a>,
    records: Vec<Value>,
    default: String,
}

impl<'a> Templates<'a> {
    async fn open(ctx: &'a Ctx, ws: &'a str, db: &str) -> Result<Templates<'a>> {
        let db = resolve_database(ctx, ws, db).await?;
        let open = OpenDatabase::open(ctx, ws, &db).await?;
        let registry = Registry::read(&open.doc);
        Ok(Templates {
            records: registry.records(),
            default: registry.default_id().to_string(),
            open,
        })
    }

    fn picked(&self, token: &str) -> Result<(String, String)> {
        let shown = read_templates(&self.records, &self.default);
        let template = pick_template(&shown, token)?;
        Ok((template.id.clone(), template.name.clone()))
    }

    fn primary(&self) -> Option<&str> {
        primary_of(&self.open.fields).map(|field| field.id.as_str())
    }

    async fn save(&self, records: &[Value], default: Option<&str>) -> Result<()> {
        write_records(&self.open.doc, records, default)?;
        self.open.save().await?;
        Ok(())
    }

    async fn save_default(&self, default: &str) -> Result<()> {
        write_default(&self.open.doc, default)?;
        self.open.save().await?;
        Ok(())
    }
}

fn print_done(ctx: &Ctx, value: &Value, line: String) {
    if ctx.json {
        print_json(value);
    } else {
        println!("{}", term_safe_line(&line));
    }
}

pub async fn add(ctx: &Ctx, ws: &str, args: &AddArgs) -> Result<()> {
    let name = valid_name(&args.name)?;
    let templates = Templates::open(ctx, ws, &args.db).await?;
    let cells = given_cells(&templates.open.fields, &args.cell)?;
    let id = uuid::Uuid::new_v4().to_string();
    let record = new_record(&id, name, templates.primary(), cells, now_ms());
    let mut records = templates.records.clone();
    records.push(record);
    templates
        .save(&records, args.default.then_some(id.as_str()))
        .await?;
    let db = &templates.open.id;
    print_done(
        ctx,
        &json!({"database_id": db, "id": id, "name": name, "default": args.default}),
        format!(
            "Created template {name:?} ({id}) in database {db}{}",
            if args.default {
                ", the default template"
            } else {
                ""
            }
        ),
    );
    Ok(())
}

pub async fn duplicate(ctx: &Ctx, ws: &str, db: &str, token: &str) -> Result<()> {
    let templates = Templates::open(ctx, ws, db).await?;
    let (source_id, _) = templates.picked(token)?;
    let source = record_of(&templates.records, &source_id)?;
    let id = uuid::Uuid::new_v4().to_string();
    let copy = copy_record(source, &id, templates.primary(), now_ms())?;
    let name = copy["name"].as_str().unwrap_or_default().to_string();
    let records = with_copy_after(templates.records.clone(), &source_id, copy);
    templates.save(&records, None).await?;
    let db = &templates.open.id;
    print_done(
        ctx,
        &json!({"database_id": db, "id": id, "name": name, "source_id": source_id}),
        format!("Duplicated template {source_id} as {name:?} ({id})"),
    );
    Ok(())
}

pub async fn rename(ctx: &Ctx, ws: &str, db: &str, token: &str, new_name: &str) -> Result<()> {
    let new_name = valid_name(new_name)?;
    let templates = Templates::open(ctx, ws, db).await?;
    let (id, old_name) = templates.picked(token)?;
    let changed = old_name != new_name;
    if changed {
        let renamed = renamed_record(
            record_of(&templates.records, &id)?,
            new_name,
            templates.primary(),
            now_ms(),
        );
        let records: Vec<Value> = templates
            .records
            .iter()
            .map(|record| {
                if id_of(record) == id {
                    renamed.clone()
                } else {
                    record.clone()
                }
            })
            .collect();
        templates.save(&records, None).await?;
    }
    let db = &templates.open.id;
    print_done(
        ctx,
        &json!({"database_id": db, "id": id, "old_name": old_name, "name": new_name, "changed": changed}),
        if changed {
            format!("Renamed template {old_name:?} to {new_name:?} ({id})")
        } else {
            format!("Template {id} already has the name {new_name:?}.")
        },
    );
    Ok(())
}

pub async fn remove(ctx: &Ctx, ws: &str, db: &str, token: &str, yes: bool) -> Result<()> {
    let templates = Templates::open(ctx, ws, db).await?;
    let (id, name) = templates.picked(token)?;
    let db = &templates.open.id;
    let was_default = templates.default == id;
    if !yes {
        if !ctx.json {
            println!(
                "Would delete template {:?} ({id}) of database {db}{}.",
                term_safe_line(&name),
                if was_default {
                    ", the default template"
                } else {
                    ""
                }
            );
        }
        return Err(Error::Validation(
            "Nothing was deleted. Run it again with --yes to delete this template.".into(),
        ));
    }
    let records: Vec<Value> = templates
        .records
        .iter()
        .filter(|record| id_of(record) != id)
        .cloned()
        .collect();
    templates.save(&records, was_default.then_some("")).await?;
    print_done(
        ctx,
        &json!({"database_id": db, "id": id, "name": name, "deleted": true, "was_default": was_default}),
        format!("Deleted template {name:?} ({id})"),
    );
    Ok(())
}

pub async fn set_default(ctx: &Ctx, ws: &str, args: &DefaultArgs) -> Result<()> {
    let templates = Templates::open(ctx, ws, &args.db).await?;
    let db = &templates.open.id;
    let Some(token) = &args.template else {
        if !templates.default.is_empty() {
            templates.save_default("").await?;
        }
        print_done(
            ctx,
            &json!({"database_id": db, "default": null}),
            format!("Database {db} has no default template"),
        );
        return Ok(());
    };
    let (id, name) = templates.picked(token)?;
    if templates.default != id {
        templates.save_default(&id).await?;
    }
    print_done(
        ctx,
        &json!({"database_id": db, "default": id, "name": name}),
        format!("Template {name:?} ({id}) is the default template of database {db}"),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(id: &str, field_type: i64, primary: bool) -> DatabaseField {
        let options = json!({"options": [
            {"id": "o1", "name": "Bug", "color": "Purple"},
            {"id": "o2", "name": "Chore", "color": "Pink"}
        ]});
        DatabaseField {
            id: id.into(),
            name: id.into(),
            field_type,
            primary,
            option: json!({"content": options.to_string()}),
            options_by_type: Value::Null,
        }
    }

    fn fields() -> Vec<DatabaseField> {
        vec![
            field("Name", FIELD_TYPE_RICH_TEXT, true),
            field("Notes", FIELD_TYPE_RICH_TEXT, false),
            field("Points", FIELD_TYPE_NUMBER, false),
            field("Due", FIELD_TYPE_DATE_TIME, false),
            field("Kind", FIELD_TYPE_SINGLE_SELECT, false),
            field("Tags", FIELD_TYPE_MULTI_SELECT, false),
            field("Done", FIELD_TYPE_CHECKBOX, false),
            field("Link", FIELD_TYPE_URL, false),
            field("People", 15, false),
        ]
    }

    fn cells(args: &[&str]) -> Result<Vec<Value>> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        given_cells(&fields(), &args)
    }

    #[test]
    fn the_cells_of_a_template_are_stored_typed_as_the_web_app_stores_them() {
        let stored = cells(&[
            "Notes= Steps to repeat ",
            "Points=7",
            "Due=2026-12-20",
            "Kind=Bug",
            "Tags=Chore,o1",
            "Done=true",
            "Link=https://example.com/x",
        ])
        .unwrap();
        assert_eq!(
            stored,
            [
                json!({"field_id": "Notes", "type": "text", "value": "Steps to repeat"}),
                json!({"field_id": "Points", "type": "number", "value": "7"}),
                json!({"field_id": "Due", "type": "date_time", "value": 1797768000}),
                json!({"field_id": "Kind", "type": "select", "value": ["o1"]}),
                json!({"field_id": "Tags", "type": "select", "value": ["o2", "o1"]}),
                json!({"field_id": "Done", "type": "checkbox", "value": true}),
                json!({"field_id": "Link", "type": "url", "value": "https://example.com/x"}),
            ]
        );
    }

    #[test]
    fn the_cells_appf_stores_in_a_template_are_the_cells_it_gives_a_new_row() {
        let stored =
            cells(&["Points=7", "Due=2026-12-20", "Tags=Bug,Chore", "Done=false"]).unwrap();
        let record = new_record("a0000001-0000-4000-8000-000000000001", "T", None, stored, 1);
        let template = read_templates(&[record], "").remove(0);
        assert_eq!(
            crate::templates::template_cells(&template, &fields()).unwrap(),
            ["Points=7", "Due=2026-12-20", "Tags=o1,o2", "Done=false"]
        );
    }

    #[test]
    fn a_cell_given_twice_keeps_the_last_value() {
        let stored = cells(&["Points=1", "Notes=a", "Points=2"]).unwrap();
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[1]["value"], "2");
    }

    #[test]
    fn the_primary_cell_an_empty_cell_and_a_cell_appf_cannot_store_are_refused() {
        let refused = |arg: &str| cells(&[arg]).unwrap_err().to_string();
        assert!(refused("Name=x").contains("primary cell of a template is its name"));
        assert!(refused("Notes=  ").contains("needs a value"));
        assert!(refused("Kind=").contains("needs a value"));
        assert!(refused("Kind=Nope").contains("has no option"));
        assert!(refused("Points=many").contains("Points"));
        assert!(refused("People=[\"u\"]").contains("cannot put its cell in a template yet"));
        assert!(refused("Nope=1").contains("No field"));
    }

    #[test]
    fn a_date_with_a_time_or_an_end_is_refused_as_a_template_keeps_one_day() {
        let refused = |arg: &str| cells(&[arg]).unwrap_err().to_string();
        assert!(refused("Due=2026-12-20T10:00:00Z").contains("one day"));
        assert!(refused(r#"Due={"start":"2026-12-20","end":"2026-12-22"}"#).contains("one day"));
    }

    #[test]
    fn a_new_template_is_the_record_new_template_of_the_web_app_writes() {
        let id = "a0000001-0000-4000-8000-000000000001";
        let given = cells(&["Points=7"]).unwrap();
        let record = new_record(id, "Bug report", Some("Name"), given, 1_786_532_422_845);
        assert_eq!(
            record,
            json!({
                "template_id": id,
                "name": "Bug report",
                "doc_view_id": row_document_id(id),
                "doc_data": [],
                "is_document_empty": true,
                "embedded_databases": [],
                "default_cells": [
                    {"field_id": "Name", "type": "text", "value": "Bug report"},
                    {"field_id": "Points", "type": "number", "value": "7"}
                ],
                "icon": "",
                "cover": "",
                "created_at_ms": 1_786_532_422_845_i64,
                "updated_at_ms": 1_786_532_422_845_i64,
            })
        );
        let shown = read_templates(&[record], id);
        assert_eq!(
            (shown.len(), shown[0].is_default, shown[0].has_body),
            (1, true, false)
        );
    }

    #[test]
    fn a_copy_is_named_copy_in_its_name_and_its_primary_cell_and_keeps_the_rest() {
        let source = json!({
            "template_id": "t1", "name": "Bug report", "doc_view_id": "d1", "doc_data": [],
            "is_document_empty": true, "embedded_databases": [],
            "default_cells": [
                {"field_id": "Points", "type": "number", "value": "7"},
                {"field_id": "Name", "type": "text", "value": "Bug report"}
            ],
            "icon": "🐞", "created_at_ms": 1, "updated_at_ms": 2, "kept_for_later": {"a": 1}
        });
        let id = "a0000002-0000-4000-8000-000000000002";
        let copy = copy_record(&source, id, Some("Name"), 9).unwrap();
        assert_eq!(
            copy,
            json!({
                "template_id": id, "name": "Bug report (Copy)", "doc_view_id": row_document_id(id),
                "doc_data": [], "is_document_empty": true, "embedded_databases": [],
                "default_cells": [
                    {"field_id": "Points", "type": "number", "value": "7"},
                    {"field_id": "Name", "type": "text", "value": "Bug report (Copy)"}
                ],
                "icon": "🐞", "cover": "", "created_at_ms": 9, "updated_at_ms": 9,
                "kept_for_later": {"a": 1}
            })
        );
    }

    #[test]
    fn a_copy_of_a_template_of_an_older_app_keeps_its_cells_and_gets_the_title() {
        let source = json!({"template_id": "t1", "name": "Old", "doc_view_id": "d1",
            "default_cells": {"Points": "7"}});
        let copy = copy_record(
            &source,
            "a0000002-0000-4000-8000-000000000002",
            Some("Name"),
            9,
        )
        .unwrap();
        assert_eq!(
            copy["default_cells"],
            json!([
                {"field_id": "Name", "type": "text", "value": "Old (Copy)"},
                {"field_id": "Points", "type": "legacy", "value": "7"}
            ])
        );
    }

    #[test]
    fn a_renamed_template_has_the_new_name_in_its_name_and_its_primary_cell_and_keeps_the_rest() {
        let record = json!({
            "template_id": "t1", "name": "Bug report", "doc_view_id": "d1", "doc_data": ["kept"],
            "is_document_empty": false, "embedded_databases": [],
            "default_cells": [
                {"field_id": "Points", "type": "number", "value": "7"},
                {"field_id": "Name", "type": "text", "value": "Bug report"}
            ],
            "icon": "🐞", "cover": "", "created_at_ms": 1, "updated_at_ms": 2,
            "kept_for_later": {"a": 1}
        });
        assert_eq!(
            renamed_record(&record, "Defect", Some("Name"), 9),
            json!({
                "template_id": "t1", "name": "Defect", "doc_view_id": "d1", "doc_data": ["kept"],
                "is_document_empty": false, "embedded_databases": [],
                "default_cells": [
                    {"field_id": "Points", "type": "number", "value": "7"},
                    {"field_id": "Name", "type": "text", "value": "Defect"}
                ],
                "icon": "🐞", "cover": "", "created_at_ms": 1, "updated_at_ms": 9,
                "kept_for_later": {"a": 1}
            })
        );
    }

    #[test]
    fn a_renamed_template_of_an_older_app_keeps_its_cells_and_gets_the_title() {
        let record = json!({"template_id": "t1", "name": "Old", "doc_view_id": "d1",
            "default_cells": {"Points": "7"}});
        assert_eq!(
            renamed_record(&record, "New", Some("Name"), 9)["default_cells"],
            json!([
                {"field_id": "Name", "type": "text", "value": "New"},
                {"field_id": "Points", "type": "legacy", "value": "7"}
            ])
        );
    }

    #[test]
    fn a_template_with_a_page_is_not_copied() {
        let source = json!({"template_id": "t1", "name": "With page", "doc_view_id": "d1",
            "is_document_empty": false});
        let refused = copy_record(&source, "a0000002-0000-4000-8000-000000000002", None, 9)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("\"With page\" has a page"), "{refused}");
    }

    #[test]
    fn a_copy_goes_right_after_its_source() {
        let record = |id: &str| json!({"template_id": id});
        let records = vec![record("a"), record("b")];
        let ids = |records: Vec<Value>| -> Vec<String> {
            records
                .iter()
                .map(|record| id_of(record).to_string())
                .collect()
        };
        assert_eq!(
            ids(with_copy_after(records.clone(), "a", record("c"))),
            ["a", "c", "b"]
        );
        assert_eq!(
            ids(with_copy_after(records, "b", record("c"))),
            ["a", "b", "c"]
        );
    }

    #[test]
    fn a_template_needs_a_name() {
        assert_eq!(valid_name("  Bug report ").unwrap(), "Bug report");
        assert!(valid_name("  ").is_err());
    }
}
