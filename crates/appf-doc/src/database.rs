use std::time::Duration;

use appf_core::client::path_segment;
use appf_core::collab_edit::{
    fetch_collab_doc, push_web_update, seed_dashboard, COLLAB_TYPE_DATABASE,
};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};
use tokio::time::Instant;
use uuid::Uuid;
use yrs::{ReadTxn, Transact};

use crate::dashboard_copy::copy_dashboard;
use crate::slash::{add_database_view, Made};

const NEVER_RESTORED: &str = "00000000-0000-0000-0000-000000000000";
const NEW_DATABASE_NAME: &str = "New Database";
const NEW_DATABASE_ROWS: usize = 3;
const RETRY_LATER: i64 = -5;
const MAX_ATTEMPTS: u32 = 16;
const RETRY_WINDOW: Duration = Duration::from_secs(30);
const FIRST_DELAY: Duration = Duration::from_millis(100);
const LONGEST_DELAY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Grid,
    Board,
    Calendar,
    Chart,
    List,
    Gallery,
    Feed,
    Timeline,
    Dashboard,
}

struct Facts {
    block_type: &'static str,
    view_name: &'static str,
    in_folder: i64,
    in_database: i64,
}

impl Layout {
    fn facts(self) -> Facts {
        let (block_type, view_name, in_folder, in_database) = match self {
            Layout::Grid => ("grid", "Grid", 1, 0),
            Layout::Board => ("board", "Board", 2, 1),
            Layout::Calendar => ("calendar", "Calendar", 3, 2),
            Layout::Chart => ("chart", "Chart", 5, 3),
            Layout::List => ("list", "List", 6, 4),
            Layout::Gallery => ("gallery", "Gallery", 7, 5),
            Layout::Feed => ("feed", "Feed", 8, 6),
            Layout::Timeline => ("timeline", "Timeline", 10, 8),
            Layout::Dashboard => ("dashboard", "Dashboard", 11, 9),
        };
        Facts {
            block_type,
            view_name,
            in_folder,
            in_database,
        }
    }

    pub(crate) fn block_type(self) -> &'static str {
        self.facts().block_type
    }

    pub(crate) fn number_in_folder(self) -> i64 {
        self.facts().in_folder
    }

    pub(crate) fn uses_older_request(self) -> bool {
        matches!(self, Layout::Grid | Layout::Board | Layout::Calendar)
    }

    fn starts_with_rows(self) -> bool {
        !matches!(self, Layout::Calendar | Layout::Timeline)
    }

    async fn timezone(self, ctx: &Ctx) -> Result<Option<String>> {
        match self {
            Layout::Calendar | Layout::Timeline => user_timezone(ctx).await.map(Some),
            _ => Ok(None),
        }
    }
}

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

fn new_id() -> String {
    Uuid::new_v4().to_string()
}

async fn user_timezone(ctx: &Ctx) -> Result<String> {
    let profile = ctx.get("/api/user/profile", &[]).await?;
    let saved = |key: &str| {
        profile
            .pointer(&format!("/metadata/timezone/{key}"))
            .and_then(Value::as_str)
            .filter(|zone| !zone.is_empty())
    };
    Ok(saved("timezone")
        .or_else(|| saved("default_timezone"))
        .unwrap_or("UTC")
        .to_string())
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
            "name": layout.facts().view_name,
            "layout": layout.facts().in_database,
            "embedded": true,
            "initial_row_ids": row_ids,
            "timezone_id": layout.timezone(ctx).await?,
        },
    });
    create_default(ctx, ws, "database", &body, &container).await?;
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
        "name": Layout::Dashboard.facts().view_name,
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
    let state_path = format!(
        "/api/workspace/{ws}/database/{}/restore-state",
        path_segment(&source.id)?
    );
    let state = ctx.get(&state_path, &[]).await?;
    let restore_id = state
        .get("database_restore_id")
        .and_then(Value::as_str)
        .unwrap_or(NEVER_RESTORED);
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
            "layout": layout.facts().in_database,
            "name": name,
            "embedded": true,
            "timezone_id": layout.timezone(ctx).await?,
        },
        "position": {"kind": "end"},
    });
    create_default(ctx, ws, "database-view", &body, &view).await?;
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
    let doc = fetch_collab_doc(&ctx.client, ws, database, COLLAB_TYPE_DATABASE).await?;
    let before = doc.transact().state_vector();
    seed_dashboard(&doc, database, &view)?;
    push_web_update(
        &ctx.client,
        ws,
        database,
        COLLAB_TYPE_DATABASE,
        &doc,
        &before,
    )
    .await?;
    made.view_id = Some(view);
    Ok(())
}

async fn create_default(ctx: &Ctx, ws: &str, what: &str, body: &Value, page: &str) -> Result<()> {
    let path = format!("/api/workspace/{ws}/v2/page-view/{what}/default");
    let started = Instant::now();
    let mut refusals = 0;
    loop {
        let error = match ctx.send(Method::POST, &path, Some(body.clone())).await {
            Ok(answer)
                if answer.pointer("/result/view_id").and_then(Value::as_str) == Some(page) =>
            {
                return Ok(())
            }
            Ok(_) => Error::Other("the server's answer does not name the new page".into()),
            Err(error) => error,
        };
        if is_retry_later(&error) {
            refusals += 1;
            if let Some(delay) = delay_before_repeat(refusals, started.elapsed()) {
                tokio::time::sleep(delay).await;
                continue;
            }
        }
        return Err(not_created(&error, Some(page)));
    }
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

pub(crate) fn is_retry_later(error: &Error) -> bool {
    matches!(
        error,
        Error::Api {
            code: Some(RETRY_LATER),
            ..
        }
    )
}

fn is_refusal(error: &Error) -> bool {
    match error {
        Error::Api { status, .. } => status.is_some_and(|status| status < 500),
        Error::NotAuthenticated(_) | Error::Validation(_) => true,
        _ => false,
    }
}

pub(crate) fn delay_before_repeat(refusals: u32, elapsed: Duration) -> Option<Duration> {
    if refusals >= MAX_ATTEMPTS {
        return None;
    }
    let delay = FIRST_DELAY
        .saturating_mul(1 << (refusals - 1))
        .min(LONGEST_DELAY);
    (elapsed + delay < RETRY_WINDOW).then_some(delay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repeats_start_fast_slow_down_and_stop() {
        let none = Duration::ZERO;
        let delay = |refusals| delay_before_repeat(refusals, none).map(|d| d.as_millis());
        assert_eq!(
            (1..=7).map(delay).collect::<Vec<_>>(),
            [100, 200, 400, 800, 1600, 2000, 2000].map(Some)
        );
        assert_eq!(delay(15), Some(2000));
        assert_eq!(delay(16), None);
        assert_eq!(delay_before_repeat(1, Duration::from_secs(30)), None);
        assert_eq!(delay_before_repeat(8, Duration::from_millis(28_500)), None);
    }
}
