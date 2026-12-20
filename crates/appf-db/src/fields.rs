use appf_core::collab_edit::*;
use appf_core::collab_fields::{
    add_database_field, change_type_option, duplicate_database_field, set_field_visibility,
    CellChange, DatabaseField, NewCell, TypeOptionChange, HIDDEN, SHOWN,
};
use appf_core::output::{print_json, term_safe_line};
use appf_core::{Ctx, Error, Result};
use serde_json::{json, Value};

use crate::columns::open_with_fields_in_view_order;
use crate::kinds::{field_type_id, field_type_name};
use crate::open::OpenDatabase;
use crate::setup::{type_option, SetupArgs, Wanted};
use crate::two_way::{make_two_way, open_related, LimitOnTheOtherSide, Source, TwoWayArgs};
use crate::values::number_in;

const NOT_A_FIELD_YET: &str = "";

fn quoted(name: &str) -> String {
    term_safe_line(&format!("{name:?}"))
}

fn refuse_a_taken_name(fields: &[DatabaseField], name: &str) -> Result<()> {
    let wanted = name.trim().to_lowercase();
    match fields
        .iter()
        .find(|field| field.name.trim().to_lowercase() == wanted)
    {
        Some(holder) => Err(Error::Validation(format!(
            "Another field of this database is already named {name:?} (field id {}). Nothing was changed.",
            term_safe_line(&holder.id)
        ))),
        None => Ok(()),
    }
}

pub fn is_made_by_the_server(field_type: i64, setup: &SetupArgs) -> bool {
    (FIELD_TYPE_RICH_TEXT..=FIELD_TYPE_CHECKLIST).contains(&field_type) && setup.is_empty()
}

pub async fn add(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    name: &str,
    field_type: i64,
    setup: &SetupArgs,
    two_way: &TwoWayArgs,
) -> Result<String> {
    let open = OpenDatabase::open(ctx, ws, db).await?;
    let wanted = Wanted {
        id: NOT_A_FIELD_YET,
        field_type,
        current: None,
    };
    let option = type_option(&open, &wanted, setup).await?;
    let id = add_database_field(&open.doc, db, name, field_type, &option)?;
    if two_way.two_way {
        return add_two_way(ctx, &open, &id, name, &option, two_way).await;
    }
    let bytes = open.save().await?;
    if ctx.json {
        print_json(
            &json!({"id": id, "name": name, "field_type_id": field_type, "update_bytes": bytes}),
        );
    } else {
        println!("{}", added_line(name, field_type, &id));
    }
    Ok(id)
}

pub fn added_line(name: &str, field_type: i64, id: &str) -> String {
    format!(
        "Added field {} ({}) {}",
        quoted(name),
        field_type_name(field_type),
        term_safe_line(id)
    )
}

async fn add_two_way(
    ctx: &Ctx,
    open: &OpenDatabase<'_>,
    id: &str,
    name: &str,
    option: &Value,
    two_way: &TwoWayArgs,
) -> Result<String> {
    let related_id = option
        .get("database_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let other = open_related(open, related_id).await?;
    let related = other.as_ref().unwrap_or(open);
    let source = Source {
        field_id: id,
        field_name: name,
        reciprocal_name: two_way.reciprocal_name.as_deref(),
        has_cells: false,
        limit: number_in(option, "source_limit").unwrap_or(0),
    };
    let reciprocal = make_two_way(open, related, &source).await?;
    if ctx.json {
        print_json(&json!({
            "id": id, "name": name, "field_type_id": FIELD_TYPE_RELATION, "is_two_way": true,
            "reciprocal": reciprocal.json(),
        }));
    } else {
        println!(
            "Added field {} (relation, two-way) {id}; field {} {} of database {} links back",
            quoted(name),
            quoted(&reciprocal.name),
            term_safe_line(&reciprocal.field_id),
            term_safe_line(&reciprocal.database_id)
        );
    }
    Ok(id.to_string())
}

pub async fn set(ctx: &Ctx, ws: &str, db_arg: &str, token: &str, setup: &SetupArgs) -> Result<()> {
    if setup.is_empty() {
        return Err(Error::Validation(
            "Nothing to set. Give a setting, such as --formula, --number-format, --date-format or --two-way."
                .into(),
        ));
    }
    let open = open_with_fields_in_view_order(ctx, ws, db_arg).await?;
    let field = open.field(token)?;
    let wanted = Wanted {
        id: &field.id,
        field_type: field.field_type,
        current: Some(&field.option),
    };
    let option = type_option(&open, &wanted, setup).await?;
    let new_limit = match setup.relation_limit() {
        Some(limit) => LimitOnTheOtherSide::find(&open, field)
            .await?
            .map(|other_side| (other_side, limit)),
        None => None,
    };
    change_type_option(
        &open.doc,
        &open.id,
        &field.id,
        &TypeOptionChange {
            field_type: field.field_type,
            set: &changed_entries(&field.option, &option),
            remove: &[],
            becomes_the_type: false,
        },
    )?;
    if let Some((other_side, limit)) = &new_limit {
        other_side.set(&open, *limit).await?;
    }
    let bytes = open.save().await?;
    if ctx.json {
        print_json(
            &json!({"field_id": field.id, "name": field.name, "type_option": option, "update_bytes": bytes}),
        );
    } else {
        println!(
            "Changed field {} ({})",
            quoted(&field.name),
            term_safe_line(&field.id)
        );
    }
    Ok(())
}

fn changed_entries(before: &Value, after: &Value) -> Value {
    after
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, value)| before.get(key.as_str()) != Some(value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

pub async fn set_visible(
    ctx: &Ctx,
    ws: &str,
    db_arg: &str,
    token: &str,
    all_views: bool,
    visible: bool,
) -> Result<()> {
    let open = open_with_fields_in_view_order(ctx, ws, db_arg).await?;
    let db = open.id.clone();
    let field = open.field(token)?;
    if field.primary && !visible {
        return Err(Error::Validation(format!(
            "Field {:?} is the primary field, which always shows.",
            field.name
        )));
    }
    let views: Vec<(String, String)> = if all_views {
        open.views
            .iter()
            .map(|view| (view.id.clone(), view.name.clone()))
            .collect()
    } else {
        let view = open.view_named(db_arg).await?;
        vec![(view.id.clone(), view.name.clone())]
    };
    let ids: Vec<String> = views.iter().map(|(id, _)| id.clone()).collect();
    let changed = set_field_visibility(
        &open.doc,
        &db,
        &field.id,
        &ids,
        if visible { SHOWN } else { HIDDEN },
    )?;
    let bytes = if changed > 0 { open.save().await? } else { 0 };
    if ctx.json {
        print_json(&json!({
            "field_id": field.id, "name": field.name, "visible": visible,
            "views": ids, "views_changed": changed, "update_bytes": bytes,
        }));
        return Ok(());
    }
    let names: Vec<String> = views.iter().map(|(_, name)| quoted(name)).collect();
    println!(
        "Field {} {} in {}{}",
        quoted(&field.name),
        if visible { "shows" } else { "is hidden" },
        names.join(", "),
        if changed == 0 {
            " (it already was so)"
        } else {
            ""
        }
    );
    Ok(())
}

pub async fn duplicate(
    ctx: &Ctx,
    ws: &str,
    db_arg: &str,
    token: &str,
    new_name: Option<&str>,
) -> Result<()> {
    let open = open_with_fields_in_view_order(ctx, ws, db_arg).await?;
    let db = open.id.clone();
    let field = open.field(token)?;
    let name = match new_name.map(str::trim) {
        Some("") => {
            return Err(Error::Validation(
                "The name of the copy must not be empty.".into(),
            ))
        }
        Some(name) => name.to_string(),
        None => format!("{} (copy)", field.name),
    };
    refuse_a_taken_name(&open.fields, &name)?;
    let id = duplicate_database_field(&open.doc, &db, &field.id, &name)?;
    open.save().await?;
    let has_cells = !matches!(
        field.field_type,
        FIELD_TYPE_CREATED_BY
            | FIELD_TYPE_LAST_EDITED_BY
            | FIELD_TYPE_CREATED_TIME
            | FIELD_TYPE_LAST_EDITED_TIME
            | FIELD_TYPE_FORMULA
            | FIELD_TYPE_ROLLUP
    );
    let changes = if has_cells {
        open.row_ids()
    } else {
        Vec::new()
    }
    .into_iter()
    .map(|row_id| {
        let copy = CellChange {
            field_id: id.clone(),
            field_type: field.field_type,
            cell: NewCell::CopyOf(field.id.clone()),
        };
        (row_id, vec![copy])
    })
    .collect();
    let rows = open.change_cells(changes).await.map_err(|e| {
        Error::Other(format!(
            "The field {name:?} ({id}) was made, but not every cell was copied: {e}. \
             To start again, delete it with `appf db field rm {db} {id} --yes`."
        ))
    })?;
    if ctx.json {
        print_json(&json!({"id": id, "name": name, "copy_of": field.id, "rows_copied": rows}));
    } else {
        println!(
            "Copied field {} to {} {id} ({rows} cell(s))",
            quoted(&field.name),
            quoted(&name)
        );
    }
    Ok(())
}

pub async fn clear(ctx: &Ctx, ws: &str, db_arg: &str, token: &str, yes: bool) -> Result<()> {
    let open = open_with_fields_in_view_order(ctx, ws, db_arg).await?;
    let field = open.field(token)?;
    let rows = open.row_ids();
    if !yes {
        if ctx.json {
            print_json(
                &json!({"would_clear": {"field_id": field.id, "name": field.name, "rows": rows.len()}}),
            );
        } else {
            println!(
                "Would empty every cell of field {} ({}) in {} row(s) for good.",
                quoted(&field.name),
                term_safe_line(&field.id),
                rows.len()
            );
        }
        return Err(Error::Validation(
            "Nothing was cleared. Run it again with --yes to empty these cells for good.".into(),
        ));
    }
    let changes = rows
        .into_iter()
        .map(|row_id| (row_id, vec![emptied(field)]))
        .collect();
    let cleared = open.change_cells(changes).await?;
    if ctx.json {
        print_json(&json!({"field_id": field.id, "name": field.name, "rows_cleared": cleared}));
    } else {
        println!("Emptied field {} in {cleared} row(s)", quoted(&field.name));
    }
    Ok(())
}

pub fn emptied(field: &DatabaseField) -> CellChange {
    CellChange {
        field_id: field.id.clone(),
        field_type: field.field_type,
        cell: NewCell::Gone,
    }
}

pub async fn change_type(
    ctx: &Ctx,
    ws: &str,
    db_arg: &str,
    token: &str,
    new_type: &str,
    setup: &SetupArgs,
) -> Result<()> {
    let new_type = field_type_id(new_type)?;
    let open = open_with_fields_in_view_order(ctx, ws, db_arg).await?;
    let db = open.id.clone();
    let field = open.field(token)?;
    crate::retype::check(field, new_type)?;
    let used_before = field
        .options_by_type
        .get(new_type.to_string())
        .filter(|option| {
            option
                .as_object()
                .is_some_and(|entries| !entries.is_empty())
        });
    let wanted = Wanted {
        id: &field.id,
        field_type: new_type,
        current: used_before,
    };
    let mut option = type_option(&open, &wanted, setup).await?;
    let cells = crate::retype::plan(&open, field, new_type, &mut option).await?;
    if field.field_type == FIELD_TYPE_RELATION {
        change_type_option(
            &open.doc,
            &db,
            &field.id,
            &TypeOptionChange {
                field_type: FIELD_TYPE_RELATION,
                set: &json!({"is_two_way": false}),
                remove: &["reciprocal_field_id", "reciprocal_field_name"],
                becomes_the_type: false,
            },
        )?;
    }
    change_type_option(
        &open.doc,
        &db,
        &field.id,
        &TypeOptionChange {
            field_type: new_type,
            set: &option,
            remove: &[],
            becomes_the_type: true,
        },
    )?;
    open.save().await?;
    let rows = open.change_cells(cells).await.map_err(|e| {
        Error::Other(format!(
            "Field {:?} is a {} field now, but not every cell was converted: {e}.",
            field.name,
            field_type_name(new_type)
        ))
    })?;
    if ctx.json {
        print_json(&json!({
            "field_id": field.id, "name": field.name,
            "old_field_type_id": field.field_type, "field_type_id": new_type,
            "cells_rewritten": rows,
        }));
    } else {
        println!(
            "Field {} is a {} field now (it was {})",
            quoted(&field.name),
            field_type_name(new_type),
            field_type_name(field.field_type)
        );
    }
    Ok(())
}
