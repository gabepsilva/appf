use std::collections::HashMap;

use appf_core::collab_edit::*;
use appf_core::collab_fields::{DatabaseField, DatabaseView};
use appf_core::collab_views::{
    add_filter, form_questions, is_filter_group, joins_by_or, remove_filters, remove_sorts,
    set_question_required, set_sort, LAYOUT_FORM,
};
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::{Ctx, Error, Result};
use appf_formula::Clock;
use clap::{Args, Subcommand};
use serde_json::{json, Map, Value};

use crate::cmds::{items, resolve_database};
use crate::filter::{condition_in, describe, stored_condition, Condition, Family};
use crate::links::titles;
use crate::open::OpenDatabase;
use crate::order::{sort_in, stored_sorts};
use crate::values::text_in;
use crate::FIELDS_HELP;

#[derive(Debug, Args)]
pub struct ViewArg {
    #[arg(
        help = "PATH or view id of a database view; a database id does when the database has one view"
    )]
    pub view: String,
}

#[derive(Debug, Subcommand)]
pub enum FilterCmd {
    #[command(about = "Show the filters of a view")]
    List(ViewArg),
    #[command(about = "Add filters to a view")]
    Add {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            required = true,
            value_name = "FILTER",
            help = "A filter as `db rows --filter` takes it, for example 'Price > 5', or \
                    'Status is New, Confirmed' for a row with any of several options"
        )]
        filters: Vec<String>,
    },
    #[command(about = "Take filters away from a view; the rows stay")]
    Rm {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            required_unless_present_any = ["field", "all"],
            value_name = "FILTER_ID",
            help = "Ids of filters, as `db filter list` shows them"
        )]
        ids: Vec<String>,
        #[arg(
            long,
            allow_hyphen_values = true,
            conflicts_with_all = ["ids", "all"],
            help = "Every filter on this field"
        )]
        field: Option<String>,
        #[arg(long, conflicts_with = "ids", help = "Every filter of the view")]
        all: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum SortCmd {
    #[command(about = "Show the sorts of a view")]
    List(ViewArg),
    #[command(about = "Sort a view by a field, after the sorts it has")]
    Add {
        #[command(flatten)]
        view: ViewArg,
        #[arg(
            required = true,
            value_name = "FIELD [desc]",
            help = "A field and its direction, for example 'Price' or 'Price desc'. \
                    A field that is sorted already gets the new direction. \
                    When a field id starts with -, put -- before the list"
        )]
        sorts: Vec<String>,
    },
    #[command(about = "Take sorts away from a view")]
    Rm {
        #[command(flatten)]
        view: ViewArg,
        #[arg(required_unless_present = "all", help = FIELDS_HELP)]
        fields: Vec<String>,
        #[arg(long, conflicts_with = "fields", help = "Every sort of the view")]
        all: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum FormCmd {
    #[command(about = "Show the questions of a form and which need an answer")]
    List(ViewArg),
    #[command(about = "Make questions of a form required")]
    Require {
        #[command(flatten)]
        view: ViewArg,
        #[arg(required = true, help = FIELDS_HELP)]
        fields: Vec<String>,
    },
    #[command(about = "Let people leave questions of a form without an answer")]
    Optional {
        #[command(flatten)]
        view: ViewArg,
        #[arg(required = true, help = FIELDS_HELP)]
        fields: Vec<String>,
    },
}

async fn open_view<'a>(
    ctx: &'a Ctx,
    ws: &'a str,
    arg: &ViewArg,
) -> Result<(OpenDatabase<'a>, DatabaseView)> {
    let db = resolve_database(ctx, ws, &arg.view).await?;
    let open = OpenDatabase::open(ctx, ws, &db).await?;
    let view = open.view_named(&arg.view).await?.clone();
    Ok((open, view))
}

fn named(view: &DatabaseView) -> String {
    term_safe_line(&format!("{:?}", view.name))
}

struct ListedFilter {
    id: String,
    joined: &'static str,
    condition: Option<Condition>,
}

fn listed(fields: &[DatabaseField], filters: &[Value], by_or: bool) -> Vec<ListedFilter> {
    let mut found: Vec<ListedFilter> = Vec::new();
    for (index, filter) in filters.iter().enumerate() {
        let joined = match (index, by_or) {
            (0, _) => "",
            (_, true) => "or",
            (_, false) => "and",
        };
        if is_filter_group(filter) {
            let children = filter.get("children").unwrap_or(&Value::Null);
            let mut inside = listed(fields, items(children), joins_by_or(filter));
            if let Some(first) = inside.first_mut() {
                first.joined = joined;
            }
            found.extend(inside);
        } else {
            found.push(ListedFilter {
                id: str_field(filter, "id", "").to_string(),
                joined,
                condition: stored_condition(fields, filter).ok().flatten(),
            });
        }
    }
    found
}

async fn names_for(
    open: &OpenDatabase<'_>,
    conditions: &[Condition],
) -> Result<HashMap<String, String>> {
    let mut names = HashMap::new();
    let with_ids = |family: Family| {
        conditions
            .iter()
            .filter(move |condition| condition.family == family && condition.content.len() > 2)
    };
    if with_ids(Family::Person).next().is_some() {
        let path = format!("/api/workspace/{}/mentionable-person", open.ws);
        let answer = open.ctx.get(&path, &[]).await?;
        for person in items(answer.get("persons").unwrap_or(&Value::Null)) {
            let name = str_field(person, "name", "");
            let name = if name.is_empty() {
                str_field(person, "email", "")
            } else {
                name
            };
            for id in ["person_id", "uid"] {
                let id = match person.get(id) {
                    Some(Value::String(id)) => id.clone(),
                    Some(Value::Number(id)) => id.to_string(),
                    _ => continue,
                };
                names.insert(id, name.to_string());
            }
        }
    }
    for condition in with_ids(Family::Relation) {
        let field = open.fields.iter().find(|f| f.id == condition.field_id);
        let related = field.map_or("", |field| text_in(&field.option, "database_id"));
        if !related.is_empty() {
            names.extend(titles(open.ctx, open.ws, related).await?);
        }
    }
    Ok(names)
}

async fn told(open: &OpenDatabase<'_>, conditions: &[Condition]) -> Result<Vec<String>> {
    let names = names_for(open, conditions).await?;
    let clock = Clock::here();
    Ok(conditions
        .iter()
        .map(|condition| {
            describe(&open.fields, condition, &clock, &|id| {
                names.get(id).cloned()
            })
        })
        .collect())
}

async fn filter_list(ctx: &Ctx, ws: &str, arg: &ViewArg) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let found = listed(&open.fields, &view.filters, false);
    if ctx.json {
        print_json(&Value::Array(view.filters.clone()));
        return Ok(());
    }
    if found.is_empty() {
        println!("View {} has no filters.", named(&view));
        return Ok(());
    }
    let known: Vec<Condition> = found.iter().filter_map(|f| f.condition.clone()).collect();
    let mut told = told(&open, &known).await?.into_iter();
    let rows: Vec<Vec<String>> = found
        .iter()
        .map(|filter| {
            let text = match filter.condition {
                Some(_) => told.next().unwrap_or_default(),
                None => "(a filter appf cannot read)".to_string(),
            };
            vec![filter.id.clone(), filter.joined.to_string(), text]
        })
        .collect();
    print_table(&["ID", "", "FILTER"], &rows);
    Ok(())
}

fn refuse_to_store(fields: &[DatabaseField], condition: &Condition, text: &str) -> Result<()> {
    if condition.hangs_on_today {
        return Err(Error::Validation(format!(
            "appf cannot save {text:?} in a view, as it hangs on today's date. Save 'is today', 'is this week' \
             or a filter with a date, or use it with `appf db rows --filter`."
        )));
    }
    let field = fields.iter().find(|field| field.id == condition.field_id);
    if field.is_some_and(|field| field.field_type == FIELD_TYPE_ROLLUP) {
        return Err(Error::Validation(format!(
            "appf cannot save {text:?} in a view, as it is on a rollup field. Use it with `appf db rows --filter`, \
             or add it in the web app."
        )));
    }
    Ok(())
}

async fn filter_add(ctx: &Ctx, ws: &str, arg: &ViewArg, filters: &[String]) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let clock = Clock::here();
    let mut conditions = Vec::new();
    for text in filters {
        let condition = condition_in(ctx, ws, &open.fields, &clock, text).await?;
        refuse_to_store(&open.fields, &condition, text)?;
        conditions.push(condition);
    }
    let mut added = Vec::new();
    for condition in &conditions {
        let field = open.field(&condition.field_id)?;
        let mut entries = Map::from_iter([
            ("ty".to_string(), json!(field.field_type)),
            ("condition".to_string(), json!(condition.number)),
            ("content".to_string(), json!(condition.content)),
        ]);
        if field.field_type == FIELD_TYPE_FORMULA {
            let result = condition.family.field_type();
            entries.insert("rollup_target_type".into(), json!(result));
        }
        added.push(add_filter(
            &open.doc, &open.id, &view.id, &field.id, &entries,
        )?);
    }
    open.save().await?;
    if ctx.json {
        let ids: Vec<&String> = added.iter().map(|filter| &filter.id).collect();
        print_json(&json!({"view_id": view.id, "added": ids}));
        return Ok(());
    }
    for (filter, text) in added.iter().zip(told(&open, &conditions).await?) {
        println!(
            "Added filter {} to view {}: {text}",
            filter.id,
            named(&view)
        );
    }
    if added.iter().any(|filter| filter.joined_by_or) {
        eprintln!(
            "note: this view joins its filters with \"or\", so a row shows when it fits one of them."
        );
    }
    Ok(())
}

async fn filter_rm(
    ctx: &Ctx,
    ws: &str,
    arg: &ViewArg,
    ids: &[String],
    field: Option<&str>,
) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let known = listed(&open.fields, &view.filters, false);
    if let Some(unknown) = ids.iter().find(|id| !known.iter().any(|f| &f.id == *id)) {
        return Err(Error::Validation(format!(
            "View {} has no filter {unknown:?}. See `appf db filter list`.",
            named(&view)
        )));
    }
    let field = field.map(|token| open.field(token)).transpose()?;
    let matches = |filter: &Value| {
        !is_filter_group(filter)
            && match field {
                Some(field) => text_in(filter, "field_id") == field.id,
                None => ids.is_empty() || ids.iter().any(|id| text_in(filter, "id") == id),
            }
    };
    let removed = remove_filters(&open.doc, &open.id, &view.id, &matches)?;
    if removed > 0 {
        open.save().await?;
    }
    if ctx.json {
        print_json(&json!({"view_id": view.id, "removed": removed}));
    } else {
        println!("Removed {removed} filter(s) from view {}", named(&view));
    }
    Ok(())
}

pub async fn run_filter(ctx: &Ctx, ws: &str, cmd: FilterCmd) -> Result<()> {
    match cmd {
        FilterCmd::List(view) => filter_list(ctx, ws, &view).await,
        FilterCmd::Add { view, filters } => filter_add(ctx, ws, &view, &filters).await,
        FilterCmd::Rm {
            view, ids, field, ..
        } => filter_rm(ctx, ws, &view, &ids, field.as_deref()).await,
    }
}

fn direction(descending: bool) -> &'static str {
    if descending {
        "desc"
    } else {
        "asc"
    }
}

async fn sort_list(ctx: &Ctx, ws: &str, arg: &ViewArg) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    if ctx.json {
        print_json(&Value::Array(view.sorts.clone()));
        return Ok(());
    }
    let sorts = stored_sorts(&open.fields, &view.sorts);
    if sorts.is_empty() {
        println!("View {} has no sorts.", named(&view));
        return Ok(());
    }
    let rows: Vec<Vec<String>> = sorts
        .iter()
        .map(|sort| {
            let field = open.fields.iter().find(|field| field.id == sort.field_id);
            vec![
                field.map_or_else(|| sort.field_id.clone(), |field| field.name.clone()),
                direction(sort.descending).to_string(),
            ]
        })
        .collect();
    print_table(&["FIELD", "DIRECTION"], &rows);
    Ok(())
}

async fn sort_add(ctx: &Ctx, ws: &str, arg: &ViewArg, texts: &[String]) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let sorts = texts
        .iter()
        .map(|text| sort_in(&open.fields, text))
        .collect::<Result<Vec<_>>>()?;
    let mut ids = Vec::new();
    for sort in &sorts {
        ids.push(set_sort(
            &open.doc,
            &open.id,
            &view.id,
            &sort.field_id,
            sort.descending,
        )?);
    }
    open.save().await?;
    if ctx.json {
        print_json(&json!({"view_id": view.id, "sorts": ids}));
        return Ok(());
    }
    for sort in &sorts {
        let field = open.field(&sort.field_id)?;
        println!(
            "View {} is sorted by {} {}",
            named(&view),
            term_safe_line(&format!("{:?}", field.name)),
            direction(sort.descending)
        );
    }
    Ok(())
}

async fn sort_rm(ctx: &Ctx, ws: &str, arg: &ViewArg, tokens: &[String]) -> Result<()> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    let mut removed = 0;
    if tokens.is_empty() {
        removed = remove_sorts(&open.doc, &open.id, &view.id, None)?;
    }
    for token in tokens {
        let field = open.field(token)?;
        let count = remove_sorts(&open.doc, &open.id, &view.id, Some(&field.id))?;
        if count == 0 {
            return Err(Error::Validation(format!(
                "View {} is not sorted by {:?}.",
                named(&view),
                field.name
            )));
        }
        removed += count;
    }
    if removed > 0 {
        open.save().await?;
    }
    if ctx.json {
        print_json(&json!({"view_id": view.id, "removed": removed}));
    } else {
        println!("Removed {removed} sort(s) from view {}", named(&view));
    }
    Ok(())
}

pub async fn run_sort(ctx: &Ctx, ws: &str, cmd: SortCmd) -> Result<()> {
    match cmd {
        SortCmd::List(view) => sort_list(ctx, ws, &view).await,
        SortCmd::Add { view, sorts } => sort_add(ctx, ws, &view, &sorts).await,
        SortCmd::Rm { view, fields, .. } => sort_rm(ctx, ws, &view, &fields).await,
    }
}

async fn open_form<'a>(
    ctx: &'a Ctx,
    ws: &'a str,
    arg: &ViewArg,
) -> Result<(OpenDatabase<'a>, DatabaseView)> {
    let (open, view) = open_view(ctx, ws, arg).await?;
    if view.layout != LAYOUT_FORM {
        return Err(Error::Validation(format!(
            "View {} is not a form. Give the path or the id of a form view.",
            named(&view)
        )));
    }
    Ok((open, view))
}

async fn form_list(ctx: &Ctx, ws: &str, arg: &ViewArg) -> Result<()> {
    let (open, view) = open_form(ctx, ws, arg).await?;
    let questions: Vec<(&DatabaseField, bool)> = form_questions(&view.form_fields, &view.field_ids)
        .iter()
        .filter_map(|question| {
            let field = open.fields.iter().find(|f| f.id == question.field_id)?;
            Some((field, question.required))
        })
        .collect();
    if ctx.json {
        let listed: Vec<Value> = questions
            .iter()
            .map(|(field, required)| {
                json!({"field_id": field.id, "name": field.name, "required": required})
            })
            .collect();
        print_json(&Value::Array(listed));
        return Ok(());
    }
    let rows: Vec<Vec<String>> = questions
        .iter()
        .map(|(field, required)| {
            let need = if *required { "required" } else { "" };
            vec![field.id.clone(), field.name.clone(), need.to_string()]
        })
        .collect();
    print_table(&["ID", "QUESTION", ""], &rows);
    Ok(())
}

async fn form_set(
    ctx: &Ctx,
    ws: &str,
    arg: &ViewArg,
    tokens: &[String],
    required: bool,
) -> Result<()> {
    let (open, view) = open_form(ctx, ws, arg).await?;
    let fields = tokens
        .iter()
        .map(|token| open.field(token))
        .collect::<Result<Vec<_>>>()?;
    for field in &fields {
        set_question_required(&open.doc, &open.id, &view.id, &field.id, required)?;
    }
    open.save().await?;
    if ctx.json {
        let ids: Vec<&String> = fields.iter().map(|field| &field.id).collect();
        print_json(&json!({"view_id": view.id, "fields": ids, "required": required}));
        return Ok(());
    }
    for field in &fields {
        println!(
            "Question {} of form {} is {} now",
            term_safe_line(&format!("{:?}", field.name)),
            named(&view),
            if required { "required" } else { "optional" }
        );
    }
    Ok(())
}

pub async fn run_form(ctx: &Ctx, ws: &str, cmd: FormCmd) -> Result<()> {
    match cmd {
        FormCmd::List(view) => form_list(ctx, ws, &view).await,
        FormCmd::Require { view, fields } => form_set(ctx, ws, &view, &fields, true).await,
        FormCmd::Optional { view, fields } => form_set(ctx, ws, &view, &fields, false).await,
    }
}
