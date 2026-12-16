use appf_core::view_create::{
    add_database_view, create_default, fill_dashboard, is_refusal, new_id, restore_id,
};
use appf_core::{Ctx, Error, Result};
use serde_json::{json, Value};

pub(crate) use appf_core::view_create::{delay_before_repeat, is_retry_later, Layout};

use crate::dashboard_copy::copy_dashboard;
use crate::slash::Made;

const NEW_DATABASE_NAME: &str = "New Database";
const NEW_DATABASE_ROWS: usize = 3;

pub(crate) struct SourceDatabase {
    pub id: String,
    pub name: String,
    pub view_id: Option<String>,
    pub dashboard: Option<String>,
}

pub(crate) fn view_to_copy<'a>(views: &'a [Value], wanted: Option<&str>) -> Option<&'a str> {
    views
        .iter()
        .filter(|view| {
            view.get("layout").and_then(Value::as_i64) != Some(Layout::Dashboard.number_in_folder())
        })
        .filter_map(|view| view.get("view_id").and_then(Value::as_str))
        .find(|id| wanted.is_none_or(|wanted| wanted == *id))
}

pub(crate) async fn create_database(
    ctx: &Ctx,
    ws: &str,
    parent: &str,
    layout: Layout,
    name: Option<&str>,
    made: &mut Made,
) -> Result<()> {
    let rows = if layout.starts_with_rows() {
        NEW_DATABASE_ROWS
    } else {
        0
    };
    let row_ids: Vec<String> = (0..rows).map(|_| new_id()).collect();
    let (container, view, database) = (new_id(), new_id(), new_id());
    let body = json!({
        "schema_version": "v1",
        "request_id": new_id(),
        "parent_view_id": parent,
        "name": name.unwrap_or(NEW_DATABASE_NAME),
        "position": {"kind": "start"},
        "container_id": container,
        "database": {
            "database_id": database,
            "view_id": view,
            "name": layout.view_name(),
            "layout": layout.number_in_database(),
            "embedded": true,
            "initial_row_ids": row_ids,
            "timezone_id": layout.timezone(ctx).await?,
        },
    });
    create_default_page(ctx, ws, "database", &body, &container).await?;
    made.pages_to_trash.push(container);
    made.view_id = Some(view);
    made.database_id = Some(database);
    Ok(())
}

pub(crate) async fn create_dashboard(
    ctx: &Ctx,
    ws: &str,
    parent: &str,
    name: Option<&str>,
    made: &mut Made,
) -> Result<()> {
    create_database(ctx, ws, parent, Layout::Grid, name, made).await?;
    let grid = made.view_id.take().unwrap_or_default();
    let database = made.database_id.clone().unwrap_or_default();
    let body = json!({
        "parent_view_id": parent,
        "prev_view_id": grid,
        "database_id": database,
        "layout": Layout::Dashboard.number_in_folder(),
        "name": Layout::Dashboard.view_name(),
        "embedded": true,
    });
    add_dashboard_view(ctx, ws, &grid, &database, body, None, made).await
}

pub(crate) async fn create_linked_view(
    ctx: &Ctx,
    ws: &str,
    parent: &str,
    layout: Layout,
    name: &str,
    source: &SourceDatabase,
    made: &mut Made,
) -> Result<()> {
    made.database_id = Some(source.id.clone());
    if layout == Layout::Dashboard {
        let body = json!({
            "parent_view_id": parent,
            "database_id": source.id,
            "layout": layout.number_in_folder(),
            "name": name,
            "embedded": true,
        });
        let copy_of = source.dashboard.as_deref();
        return add_dashboard_view(ctx, ws, parent, &source.id, body, copy_of, made).await;
    }
    let restore_id = restore_id(ctx, ws, &source.id).await?;
    let view = new_id();
    let body = json!({
        "schema_version": "v1",
        "request_id": new_id(),
        "database_restore_id": restore_id,
        "view": {
            "database_id": source.id,
            "view_id": view,
            "parent_view_id": parent,
            "source_view_id": source.view_id,
            "layout": layout.number_in_database(),
            "name": name,
            "embedded": true,
            "timezone_id": layout.timezone(ctx).await?,
        },
        "position": {"kind": "end"},
    });
    create_default_page(ctx, ws, "database-view", &body, &view).await?;
    made.pages_to_trash.push(view.clone());
    made.view_id = Some(view);
    Ok(())
}

async fn add_dashboard_view(
    ctx: &Ctx,
    ws: &str,
    beside: &str,
    database: &str,
    body: Value,
    copy_of: Option<&str>,
    made: &mut Made,
) -> Result<()> {
    let view = add_database_view(ctx, ws, beside, body)
        .await
        .map_err(|error| {
            let is_the_first_step = made.pages_to_trash.is_empty();
            if is_the_first_step || !is_refusal(&error) {
                not_created(&error, None)
            } else {
                error
            }
        })?;
    made.pages_to_trash.push(view.clone());
    if let Some(source) = copy_of {
        copy_dashboard(ctx, ws, database, source, &view, made).await?;
        made.view_id = Some(view);
        return Ok(());
    }
    fill_dashboard(ctx, ws, database, &view).await?;
    made.view_id = Some(view);
    Ok(())
}

async fn create_default_page(
    ctx: &Ctx,
    ws: &str,
    what: &str,
    body: &Value,
    page: &str,
) -> Result<()> {
    create_default(ctx, ws, what, body, page)
        .await
        .map_err(|error| not_created(&error, Some(page)))
}

pub(crate) fn not_created(error: &Error, page: Option<&str>) -> Error {
    Error::Other(if is_refusal(error) {
        format!("The server did not make the database view inside the page. Nothing was added. ({error})")
    } else {
        format!(
            "The database view may have been created, but the server did not confirm it: {error}. \
             Look for it with `appf ls <PATH>`. If it is there, remove it with \
             `appf page trash {}`. Then run this again.",
            page.unwrap_or("<VIEW_ID>")
        )
    })
}
