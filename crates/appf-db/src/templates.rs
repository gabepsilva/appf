use appf_core::collab::decode_document;
use appf_core::collab_doc::COLLAB_TYPE_DOCUMENT;
use appf_core::collab_edit::{decode_doc_state, fetch_collab_doc, COLLAB_TYPE_DATABASE};
use appf_core::collab_fields::{database_fields, DatabaseField};
use appf_core::output::{print_json, print_table, term_safe_line};
use appf_core::render::document_to_markdown;
use appf_core::{Ctx, Error, Result};
use appf_formula::{Clock, Moment};
use clap::Subcommand;
use serde_json::{json, Value};
use yrs::Doc;

use crate::cmds::resolve_database;
use crate::template_edit::{self, AddArgs, DefaultArgs};
use crate::template_store::{id_of, Registry};
use crate::CellArgs;

pub const DB_HELP: &str =
    "Database id, or PATH / view id of a database view, such as a grid or a list";
pub const TEMPLATE_HELP: &str =
    "The template: its name or its id; `appf db template list` shows both";

#[derive(Debug, Subcommand)]
pub enum TemplateCmd {
    #[command(
        about = "List the row templates of a database, as Templates in the menu next to New shows them"
    )]
    List {
        #[arg(help = DB_HELP)]
        db: String,
    },
    #[command(
        about = "Make a row template, as New template in the menu next to New does: its name, \
                 which is also its primary cell, and the cells it fills"
    )]
    Add(AddArgs),
    #[command(
        about = "Copy a row template as \"NAME (Copy)\" right after it, as Duplicate in the menu of a template does"
    )]
    Duplicate {
        #[arg(help = DB_HELP)]
        db: String,
        #[arg(help = TEMPLATE_HELP)]
        template: String,
    },
    #[command(
        about = "Rename a row template, as the web app does: its name and its primary cell, so a row made \
                 from it starts with the new title"
    )]
    Rename {
        #[arg(help = DB_HELP)]
        db: String,
        #[arg(help = TEMPLATE_HELP)]
        template: String,
        #[arg(help = "The new name of the template")]
        new_name: String,
    },
    #[command(
        about = "Delete a row template, as Delete in the menu of a template does; rows made from it stay"
    )]
    Rm {
        #[arg(help = DB_HELP)]
        db: String,
        #[arg(help = TEMPLATE_HELP)]
        template: String,
        #[arg(
            long,
            help = "Really delete; without it the command only says what it would delete"
        )]
        yes: bool,
    },
    #[command(
        about = "Set the default row template, which New in the web app starts a row from, as Set as default does, \
                 or clear it"
    )]
    Default(DefaultArgs),
}

#[derive(Debug, Clone, PartialEq)]
pub struct RowTemplate {
    pub id: String,
    pub name: String,
    pub body_id: String,
    pub has_body: bool,
    pub cells: Vec<Value>,
    pub is_default: bool,
}

fn has_items(record: &Value, key: &str) -> bool {
    record
        .get(key)
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
}

pub fn has_page(record: &Value) -> bool {
    record.get("is_document_empty").and_then(Value::as_bool) == Some(false)
        || has_items(record, "doc_data")
        || has_items(record, "embedded_databases")
}

fn is_shown(record: &Value) -> bool {
    let has_text = |key: &str| {
        record
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty())
    };
    !id_of(record).is_empty()
        && has_text("name")
        && (has_text("doc_view_id") || has_items(record, "doc_data"))
}

pub fn read_templates(records: &[Value], default: &str) -> Vec<RowTemplate> {
    let text = |item: &Value, key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    records
        .iter()
        .filter(|item| is_shown(item))
        .map(|item| RowTemplate {
            id: text(item, "template_id"),
            name: text(item, "name"),
            body_id: text(item, "doc_view_id"),
            has_body: item.get("is_document_empty").and_then(Value::as_bool) == Some(false),
            cells: item
                .get("default_cells")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            is_default: default == id_of(item),
        })
        .collect()
}

pub fn templates_of(doc: &Doc) -> Vec<RowTemplate> {
    let registry = Registry::read(doc);
    read_templates(&registry.records(), registry.default_id())
}

pub fn pick_template<'t>(templates: &'t [RowTemplate], token: &str) -> Result<&'t RowTemplate> {
    if let Some(found) = templates.iter().find(|template| template.id == token) {
        return Ok(found);
    }
    let wanted = token.trim().to_lowercase();
    let named: Vec<&RowTemplate> = templates
        .iter()
        .filter(|template| template.name.trim().to_lowercase() == wanted)
        .collect();
    match named.as_slice() {
        [one] => Ok(one),
        [] => {
            let names: Vec<String> = templates
                .iter()
                .map(|template| format!("{:?}", template.name))
                .collect();
            Err(Error::Validation(format!(
                "No row template {:?} in this database (templates: {}).",
                term_safe_line(token),
                if names.is_empty() {
                    "none".to_string()
                } else {
                    names.join(", ")
                }
            )))
        }
        many => Err(Error::Validation(format!(
            "{} row templates are named {:?}. Give the template id instead: {}.",
            many.len(),
            term_safe_line(token),
            many.iter()
                .map(|template| template.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn date_of(seconds: i64) -> Result<String> {
    let moment = Moment::from_seconds(seconds);
    Clock::at(moment, "UTC")
        .map(|clock| clock.write(moment, "YYYY-MM-DD"))
        .ok_or_else(|| Error::Other("The template holds a date appf cannot read.".into()))
}

fn cell_text(cell: &Value) -> Result<Option<String>> {
    let value = cell.get("value").unwrap_or(&Value::Null);
    let kind = cell.get("type").and_then(Value::as_str).unwrap_or_default();
    let text = match (kind, value) {
        (_, Value::Null) => return Ok(None),
        ("text" | "url" | "number", Value::String(text)) => text.clone(),
        ("number", Value::Number(number)) => number.to_string(),
        ("checkbox", Value::Bool(checked)) => checked.to_string(),
        ("select", Value::Array(ids)) => ids
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(","),
        ("date_time", Value::Number(seconds)) => match seconds.as_i64() {
            Some(seconds) => date_of(seconds)?,
            None => return Ok(None),
        },
        _ => {
            return Err(Error::Validation(format!(
                "The template has a {kind} cell, which appf does not copy yet. Add the row in the web app, \
                 or give the cells with --cell."
            )))
        }
    };
    Ok(Some(text))
}

pub fn template_cells(template: &RowTemplate, fields: &[DatabaseField]) -> Result<Vec<String>> {
    let mut cells = Vec::new();
    for cell in &template.cells {
        let field_id = cell
            .get("field_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !fields.iter().any(|field| field.id == field_id) {
            continue;
        }
        if let Some(text) = cell_text(cell)? {
            cells.push(format!("{field_id}={text}"));
        }
    }
    Ok(cells)
}

async fn body_of(ctx: &Ctx, ws: &str, template: &RowTemplate) -> Result<Option<String>> {
    if !template.has_body || template.body_id.is_empty() {
        return Ok(None);
    }
    let data = ctx
        .get(
            &format!("/api/workspace/v1/{ws}/collab/{}", template.body_id),
            &[("collab_type", COLLAB_TYPE_DOCUMENT.to_string())],
        )
        .await?;
    let document = decode_document(&decode_doc_state(&data)?)?;
    Ok(Some(document_to_markdown(&document, None)))
}

pub struct FromTemplate {
    pub cells: CellArgs,
    pub doc: Option<String>,
}

pub async fn from_template(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    token: &str,
    given: &CellArgs,
    doc: Option<String>,
) -> Result<FromTemplate> {
    let collab = fetch_collab_doc(&ctx.client, ws, db, COLLAB_TYPE_DATABASE).await?;
    let fields = database_fields(&collab, db)?;
    let templates = templates_of(&collab);
    let template = pick_template(&templates, token)?;
    let mut cells = template_cells(template, &fields)?;
    cells.extend(given.cell.iter().cloned());
    let doc = match doc {
        Some(doc) => Some(doc),
        None => body_of(ctx, ws, template).await?,
    };
    Ok(FromTemplate {
        cells: CellArgs { cell: cells },
        doc,
    })
}

pub async fn run(ctx: &Ctx, ws: &str, cmd: TemplateCmd) -> Result<()> {
    match cmd {
        TemplateCmd::List { db } => list(ctx, ws, &db).await,
        TemplateCmd::Add(args) => template_edit::add(ctx, ws, &args).await,
        TemplateCmd::Duplicate { db, template } => {
            template_edit::duplicate(ctx, ws, &db, &template).await
        }
        TemplateCmd::Rename {
            db,
            template,
            new_name,
        } => template_edit::rename(ctx, ws, &db, &template, &new_name).await,
        TemplateCmd::Rm { db, template, yes } => {
            template_edit::remove(ctx, ws, &db, &template, yes).await
        }
        TemplateCmd::Default(args) => template_edit::set_default(ctx, ws, &args).await,
    }
}

async fn list(ctx: &Ctx, ws: &str, db: &str) -> Result<()> {
    let db = resolve_database(ctx, ws, db).await?;
    let collab = fetch_collab_doc(&ctx.client, ws, &db, COLLAB_TYPE_DATABASE).await?;
    let fields = database_fields(&collab, &db)?;
    let templates = templates_of(&collab);
    let named_cells = |template: &RowTemplate| -> Vec<String> {
        template
            .cells
            .iter()
            .filter_map(|cell| {
                let id = cell.get("field_id")?.as_str()?;
                let field = fields.iter().find(|field| field.id == id)?;
                Some(field.name.clone())
            })
            .collect()
    };
    if ctx.json {
        let listed: Vec<Value> = templates
            .iter()
            .map(|template| {
                json!({"id": template.id, "name": template.name, "default": template.is_default,
                       "has_body": template.has_body, "body_id": template.body_id,
                       "fields": named_cells(template), "cells": template.cells})
            })
            .collect();
        print_json(&json!({"database_id": db, "templates": listed}));
        return Ok(());
    }
    if templates.is_empty() {
        println!("Database {db} has no row templates.");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = templates
        .iter()
        .map(|template| {
            vec![
                term_safe_line(&template.id),
                term_safe_line(&template.name),
                if template.is_default { "default" } else { "" }.to_string(),
                if template.has_body { "yes" } else { "no" }.to_string(),
                term_safe_line(&named_cells(template).join(", ")),
            ]
        })
        .collect();
    print_table(&["ID", "NAME", "", "BODY", "FIELDS"], &rows);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORED: &str = r#"[{"template_id":"t1","name":"Bug report","doc_view_id":"d1","doc_data":[],
        "is_document_empty":false,"embedded_databases":[],"default_cells":[
        {"field_id":"name","type":"text","value":"Bug report"},
        {"field_id":"kind","type":"select","value":["o1","o2"]},
        {"field_id":"done","type":"checkbox","value":true},
        {"field_id":"points","type":"number","value":"7"},
        {"field_id":"due","type":"date_time","value":1797806784},
        {"field_id":"link","type":"url","value":"https://example.com/x"},
        {"field_id":"gone","type":"text","value":"x"}],
        "icon":"","cover":"","created_at_ms":1,"updated_at_ms":2},
        {"template_id":"t2","name":"Empty","doc_view_id":"d2","is_document_empty":true,"default_cells":[]}]"#;

    fn stored(text: &str) -> Vec<Value> {
        serde_json::from_str(text).unwrap()
    }

    fn field(id: &str) -> DatabaseField {
        DatabaseField {
            id: id.into(),
            name: id.into(),
            field_type: 0,
            primary: false,
            option: Value::Null,
            options_by_type: Value::Null,
        }
    }

    #[test]
    fn the_templates_are_read_as_the_web_app_stores_them_in_the_metas() {
        let templates = read_templates(&stored(STORED), "t2");
        assert_eq!(templates.len(), 2);
        assert_eq!(templates[0].name, "Bug report");
        assert!(templates[0].has_body && !templates[1].has_body);
        assert!(!templates[0].is_default && templates[1].is_default);
        assert!(read_templates(&[], "").is_empty());
    }

    #[test]
    fn a_record_the_web_app_does_not_show_is_not_a_template() {
        let records = stored(
            r#"[{"template_id":"t1","name":"","doc_view_id":"d1"},
                {"template_id":"t2","name":"No page"},
                {"template_id":"","name":"No id","doc_view_id":"d3"},
                {"template_id":"t4","name":"Saved page","doc_data":[1,2]},
                {"template_id":"t5","name":"Shown","doc_view_id":"d5"}]"#,
        );
        let names: Vec<String> = read_templates(&records, "")
            .into_iter()
            .map(|template| template.name)
            .collect();
        assert_eq!(names, ["Saved page", "Shown"]);
    }

    #[test]
    fn a_template_has_a_page_when_its_document_its_saved_page_or_a_database_in_it_says_so() {
        let page = |extra: Value| {
            let mut record = json!({"template_id": "t", "name": "T", "doc_view_id": "d"});
            record
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            has_page(&record)
        };
        assert!(!page(json!({})));
        assert!(!page(
            json!({"is_document_empty": true, "doc_data": [], "embedded_databases": []})
        ));
        assert!(page(json!({"is_document_empty": false})));
        assert!(page(json!({"is_document_empty": true, "doc_data": [8]})));
        assert!(page(
            json!({"embedded_databases": [{"source_view_id": "v"}]})
        ));
    }

    #[test]
    fn the_cells_of_a_template_become_cells_of_the_new_row() {
        let templates = read_templates(&stored(STORED), "");
        let fields: Vec<DatabaseField> = ["name", "kind", "done", "points", "due", "link"]
            .into_iter()
            .map(field)
            .collect();
        assert_eq!(
            template_cells(&templates[0], &fields).unwrap(),
            [
                "name=Bug report",
                "kind=o1,o2",
                "done=true",
                "points=7",
                "due=2026-12-20",
                "link=https://example.com/x"
            ]
        );
    }

    #[test]
    fn a_cell_appf_cannot_copy_is_refused() {
        let person = r#"[{"template_id":"t","name":"T","doc_view_id":"d",
            "default_cells":[{"field_id":"p","type":"person","value":["u"]}]}]"#;
        let templates = read_templates(&stored(person), "");
        let refused = template_cells(&templates[0], &[field("p")]).unwrap_err();
        assert!(refused.to_string().contains("person cell"));
    }

    #[test]
    fn a_template_is_picked_by_its_name_or_its_id() {
        let templates = read_templates(&stored(STORED), "");
        assert_eq!(pick_template(&templates, "bug report").unwrap().id, "t1");
        assert_eq!(pick_template(&templates, "t2").unwrap().name, "Empty");
        let missing = pick_template(&templates, "Nope").unwrap_err().to_string();
        assert!(missing.contains("\"Bug report\", \"Empty\""));
    }
}
