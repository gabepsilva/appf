use std::time::Duration;

use serde_json::{json, Value};
use tokio::time::Instant;
use uuid::Uuid;

use crate::client::path_segment;
use crate::collab_edit::{fetch_collab_doc, push_web_update, seed_dashboard, COLLAB_TYPE_DATABASE};
use crate::{Ctx, Error, Method, Result};
use yrs::{ReadTxn, Transact};

pub const NEVER_RESTORED: &str = "00000000-0000-0000-0000-000000000000";
const RETRY_LATER: i64 = -5;
const MAX_ATTEMPTS: u32 = 16;
const RETRY_WINDOW: Duration = Duration::from_secs(30);
const FIRST_DELAY: Duration = Duration::from_millis(100);
const LONGEST_DELAY: Duration = Duration::from_secs(2);
const NEW_DATABASE_ROWS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Grid,
    Board,
    Calendar,
    Chart,
    List,
    Gallery,
    Feed,
    Timeline,
    Dashboard,
    Form,
}

struct Facts {
    word: &'static str,
    view_name: &'static str,
    in_folder: i64,
    in_database: i64,
}

impl Layout {
    pub const ALL: [Layout; 10] = [
        Layout::Grid,
        Layout::Board,
        Layout::Calendar,
        Layout::Timeline,
        Layout::Dashboard,
        Layout::Chart,
        Layout::Form,
        Layout::List,
        Layout::Gallery,
        Layout::Feed,
    ];

    fn facts(self) -> Facts {
        let (word, view_name, in_folder, in_database) = match self {
            Layout::Grid => ("grid", "Grid", 1, 0),
            Layout::Board => ("board", "Board", 2, 1),
            Layout::Calendar => ("calendar", "Calendar", 3, 2),
            Layout::Chart => ("chart", "Chart", 5, 3),
            Layout::List => ("list", "List", 6, 4),
            Layout::Gallery => ("gallery", "Gallery", 7, 5),
            Layout::Feed => ("feed", "Feed", 8, 6),
            Layout::Form => ("form", "Form builder", 9, 7),
            Layout::Timeline => ("timeline", "Timeline", 10, 8),
            Layout::Dashboard => ("dashboard", "Dashboard", 11, 9),
        };
        Facts {
            word,
            view_name,
            in_folder,
            in_database,
        }
    }

    pub fn word(self) -> &'static str {
        self.facts().word
    }

    pub fn view_name(self) -> &'static str {
        self.facts().view_name
    }

    pub fn number_in_folder(self) -> i64 {
        self.facts().in_folder
    }

    pub fn number_in_database(self) -> i64 {
        self.facts().in_database
    }

    pub fn from_word(word: &str) -> Option<Layout> {
        let word = word.trim().to_lowercase();
        Layout::ALL.into_iter().find(|layout| layout.word() == word)
    }

    pub fn from_database_number(number: i64) -> Option<Layout> {
        Layout::ALL
            .into_iter()
            .find(|layout| layout.number_in_database() == number)
    }

    pub fn uses_older_request(self) -> bool {
        matches!(self, Layout::Grid | Layout::Board | Layout::Calendar)
    }

    pub fn starts_with_rows(self) -> bool {
        !matches!(self, Layout::Calendar | Layout::Timeline)
    }

    pub async fn timezone(self, ctx: &Ctx) -> Result<Option<String>> {
        match self {
            Layout::Calendar | Layout::Timeline => user_timezone(ctx).await.map(Some),
            _ => Ok(None),
        }
    }
}

pub fn new_id() -> String {
    Uuid::new_v4().to_string()
}

pub async fn user_timezone(ctx: &Ctx) -> Result<String> {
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

pub async fn restore_id(ctx: &Ctx, ws: &str, database_id: &str) -> Result<String> {
    let path = format!(
        "/api/workspace/{ws}/database/{}/restore-state",
        path_segment(database_id)?
    );
    let state = ctx.get(&path, &[]).await?;
    Ok(state
        .get("database_restore_id")
        .and_then(Value::as_str)
        .unwrap_or(NEVER_RESTORED)
        .to_string())
}

pub enum Place<'a> {
    Start,
    End,
    After(&'a str),
    Index(usize),
}

impl Place<'_> {
    pub fn request(&self) -> Value {
        match self {
            Place::Start => json!({"kind": "start"}),
            Place::End => json!({"kind": "end"}),
            Place::After(sibling) => json!({"kind": "after", "view_id": sibling}),
            Place::Index(index) => json!({"kind": "index", "index": index}),
        }
    }
}

pub struct NewPage<'a> {
    pub parent: &'a str,
    pub name: &'a str,
    pub place: Place<'a>,
}

pub struct NewDatabase {
    pub layout: Layout,
    pub embedded: bool,
}

pub struct MadePage {
    pub page_id: String,
    pub view_id: Option<String>,
    pub database_id: Option<String>,
}

pub fn document_page_request(page: &NewPage<'_>) -> (Value, MadePage) {
    let page_id = new_id();
    let body = json!({
        "schema_version": "v1",
        "request_id": new_id(),
        "parent_view_id": page.parent,
        "name": page.name,
        "position": page.place.request(),
        "view_id": page_id,
    });
    let made = MadePage {
        page_id,
        view_id: None,
        database_id: None,
    };
    (body, made)
}

pub async fn database_page_request(
    ctx: &Ctx,
    page: &NewPage<'_>,
    database: &NewDatabase,
) -> Result<(Value, MadePage)> {
    let layout = database.layout;
    let rows = if layout.starts_with_rows() {
        NEW_DATABASE_ROWS
    } else {
        0
    };
    let row_ids: Vec<String> = (0..rows).map(|_| new_id()).collect();
    let (page_id, view_id, database_id) = (new_id(), new_id(), new_id());
    let body = json!({
        "schema_version": "v1",
        "request_id": new_id(),
        "parent_view_id": page.parent,
        "name": page.name,
        "position": page.place.request(),
        "container_id": page_id,
        "database": {
            "database_id": database_id,
            "view_id": view_id,
            "name": layout.view_name(),
            "layout": layout.number_in_database(),
            "embedded": database.embedded,
            "initial_row_ids": row_ids,
            "timezone_id": layout.timezone(ctx).await?,
        },
    });
    let made = MadePage {
        page_id,
        view_id: Some(view_id),
        database_id: Some(database_id),
    };
    Ok((body, made))
}

pub struct NewTab<'a> {
    pub database_id: &'a str,
    pub parent: &'a str,
    pub layout: Layout,
    pub name: &'a str,
    pub copy_of: Option<&'a str>,
    pub place: Place<'a>,
    pub embedded: bool,
}

pub async fn create_database_view(ctx: &Ctx, ws: &str, tab: &NewTab<'_>) -> Result<String> {
    let view = new_id();
    let responses = (tab.layout == Layout::Form && tab.copy_of.is_none()).then(new_id);
    let position = tab.place.request();
    let body = json!({
        "schema_version": "v1",
        "request_id": new_id(),
        "database_restore_id": restore_id(ctx, ws, tab.database_id).await?,
        "view": {
            "database_id": tab.database_id,
            "view_id": view,
            "parent_view_id": tab.parent,
            "source_view_id": tab.copy_of,
            "layout": tab.layout.number_in_database(),
            "name": tab.name,
            "embedded": tab.embedded,
            "responses_view_id": responses,
            "timezone_id": tab.layout.timezone(ctx).await?,
        },
        "position": position,
    });
    create_default(ctx, ws, "database-view", &body, &view).await?;
    Ok(view)
}

pub async fn add_dashboard_tab(
    ctx: &Ctx,
    ws: &str,
    parent: &str,
    after: &str,
    database_id: &str,
    name: &str,
    embedded: bool,
) -> Result<String> {
    let body = json!({
        "parent_view_id": parent,
        "prev_view_id": after,
        "database_id": database_id,
        "layout": Layout::Dashboard.number_in_folder(),
        "name": name,
        "embedded": embedded,
    });
    let view = add_database_view(ctx, ws, after, body).await?;
    fill_dashboard(ctx, ws, database_id, &view).await?;
    Ok(view)
}

pub async fn fill_dashboard(ctx: &Ctx, ws: &str, database_id: &str, view: &str) -> Result<()> {
    let doc = fetch_collab_doc(&ctx.client, ws, database_id, COLLAB_TYPE_DATABASE).await?;
    let before = doc.transact().state_vector();
    seed_dashboard(&doc, database_id, view)?;
    push_web_update(
        &ctx.client,
        ws,
        database_id,
        COLLAB_TYPE_DATABASE,
        &doc,
        &before,
    )
    .await?;
    Ok(())
}

pub async fn add_database_view(ctx: &Ctx, ws: &str, beside: &str, body: Value) -> Result<String> {
    let answer = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{beside}/database-view"),
            Some(body),
        )
        .await?;
    view_id_of(&answer, "database view")
}

pub fn view_id_of(answer: &Value, what: &str) -> Result<String> {
    match answer.get("view_id").and_then(Value::as_str) {
        Some(id) if !id.is_empty() => Ok(id.to_string()),
        _ => Err(Error::Other(format!(
            "The server's answer for the new {what} has no view_id. Nothing was added to the document."
        ))),
    }
}

pub async fn create_default(
    ctx: &Ctx,
    ws: &str,
    what: &str,
    body: &Value,
    page: &str,
) -> Result<()> {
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
        return Err(error);
    }
}

pub fn is_retry_later(error: &Error) -> bool {
    matches!(
        error,
        Error::Api {
            code: Some(RETRY_LATER),
            ..
        }
    )
}

pub fn is_refusal(error: &Error) -> bool {
    match error {
        Error::Api { status, .. } => status.is_some_and(|status| status < 500),
        Error::NotAuthenticated(_) | Error::Validation(_) => true,
        _ => false,
    }
}

pub fn delay_before_repeat(refusals: u32, elapsed: Duration) -> Option<Duration> {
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

    #[test]
    fn a_layout_word_gives_the_numbers_of_the_web_app() {
        let board = Layout::from_word("Board").unwrap();
        assert_eq!(
            (board.number_in_folder(), board.number_in_database()),
            (2, 1)
        );
        let form = Layout::from_word("form").unwrap();
        assert_eq!((form.number_in_folder(), form.number_in_database()), (9, 7));
        assert_eq!(form.view_name(), "Form builder");
        assert_eq!(Layout::from_database_number(8), Some(Layout::Timeline));
        assert_eq!(Layout::from_word("table"), None);
    }
}
