use appf_core::client::path_segment;
use appf_core::ctx::is_uuid;
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

const PAGE_SIZE: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Inbox,
    Unread,
    Archived,
}

impl Tab {
    fn query(self) -> Option<(&'static str, String)> {
        match self {
            Tab::Inbox => None,
            Tab::Unread => Some(("unread_only", "true".into())),
            Tab::Archived => Some(("archived", "true".into())),
        }
    }
}

pub struct Listing {
    pub notifications: Vec<Value>,
    pub has_more: bool,
    pub unread_count: u64,
}

async fn notifications_path(ctx: &Ctx) -> Result<String> {
    let ws = ctx.workspace_id().await?;
    Ok(format!(
        "/api/workspace/{}/notifications",
        path_segment(&ws)?
    ))
}

async fn fetch(ctx: &Ctx, path: &str, tab: Tab, limit: Option<usize>) -> Result<Listing> {
    let mut listing = Listing {
        notifications: Vec::new(),
        has_more: false,
        unread_count: 0,
    };
    loop {
        let wanted = limit.map_or(PAGE_SIZE, |limit| {
            limit
                .saturating_sub(listing.notifications.len())
                .min(PAGE_SIZE)
        });
        if wanted == 0 {
            return Ok(listing);
        }
        let mut params = vec![
            ("offset", listing.notifications.len().to_string()),
            ("limit", wanted.to_string()),
        ];
        params.extend(tab.query());
        let page = ctx.get(path, &params).await?;
        let items = page
            .get("notifications")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        listing.has_more = page.get("has_more").and_then(Value::as_bool) == Some(true);
        if let Some(count) = page.get("unread_count").and_then(Value::as_u64) {
            listing.unread_count = count;
        }
        let got = items.len();
        listing.notifications.extend(items);
        if !listing.has_more || got == 0 {
            return Ok(listing);
        }
    }
}

pub async fn fetch_all(ctx: &Ctx) -> Result<Vec<Value>> {
    let path = notifications_path(ctx).await?;
    let mut all = fetch(ctx, &path, Tab::Inbox, None).await?.notifications;
    all.extend(fetch(ctx, &path, Tab::Archived, None).await?.notifications);
    Ok(all)
}

pub fn notification_when(notification: &Value) -> String {
    when(str_field(notification, "created_at", ""))
}

pub async fn inbox_list(ctx: &Ctx, tab: Tab, limit: usize) -> Result<()> {
    let path = notifications_path(ctx).await?;
    let listing = fetch(ctx, &path, tab, Some(limit)).await?;
    if ctx.json {
        print_json(&json!({
            "notifications": listing.notifications,
            "unread_count": listing.unread_count,
            "has_more": listing.has_more,
        }));
        return Ok(());
    }
    if listing.notifications.is_empty() {
        println!("(no notifications)");
    } else {
        let rows: Vec<Vec<String>> = listing.notifications.iter().map(notification_row).collect();
        print_table(&["NEW", "ID", "WHEN", "WHAT", "FROM", "PAGE"], &rows);
    }
    let mut footer = format!("{} unread in the Inbox", listing.unread_count);
    if listing.has_more {
        footer.push_str(&format!(
            "; only the newest {limit} are shown, raise --limit to see more"
        ));
    }
    println!("{footer}");
    Ok(())
}

pub fn notification_row(notification: &Value) -> Vec<String> {
    let metadata = notification.get("metadata").unwrap_or(&Value::Null);
    let place = match str_field(metadata, "page_name", "") {
        "" => str_field(metadata, "workspace_name", ""),
        page => page,
    };
    vec![
        if notification.get("is_read").and_then(Value::as_bool) == Some(true) {
            String::new()
        } else {
            "*".into()
        },
        str_field(notification, "id", "").to_string(),
        notification_when(notification),
        what(notification),
        first_text(metadata, &["actor_name", "requester_name", "inviter_name"]).to_string(),
        place.to_string(),
    ]
}

fn first_text<'a>(metadata: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .map(|key| str_field(metadata, key, ""))
        .find(|text| !text.is_empty())
        .unwrap_or("")
}

fn when(created_at: &str) -> String {
    match created_at.split_once('T') {
        Some((day, time)) => format!("{day} {}", time.get(..5).unwrap_or(time)),
        None => created_at.to_string(),
    }
}

pub fn what(notification: &Value) -> String {
    let kind = str_field(notification, "type", "unknown").replace('_', " ");
    let metadata = notification.get("metadata").unwrap_or(&Value::Null);
    match first_text(metadata, &["new_access_level", "access_level", "new_role"]) {
        "" => kind,
        access => format!("{kind}: {access}"),
    }
}

pub fn check_ids(ids: &[String], known: &[Value]) -> Result<()> {
    if let Some(bad) = ids.iter().find(|id| !is_uuid(id)) {
        return Err(Error::Validation(format!(
            "'{bad}' is not a notification id. `appf inbox` lists them in the ID column."
        )));
    }
    let missing: Vec<&str> = ids
        .iter()
        .filter(|id| {
            !known
                .iter()
                .any(|n| str_field(n, "id", "").eq_ignore_ascii_case(id))
        })
        .map(String::as_str)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "No notification {} in your inbox or archive. `appf inbox` lists them. Nothing was changed.",
        missing.join(", ")
    )))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Read,
    Archive,
}

impl Action {
    fn endpoint(self, all: bool) -> &'static str {
        match (self, all) {
            (Action::Read, false) => "read",
            (Action::Read, true) => "read-all",
            (Action::Archive, false) => "archive",
            (Action::Archive, true) => "archive-all",
        }
    }

    fn done(self) -> &'static str {
        match self {
            Action::Read => "marked as read",
            Action::Archive => "archived",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Action::Read => "read",
            Action::Archive => "archived",
        }
    }
}

pub async fn inbox_act(ctx: &Ctx, action: Action, ids: &[String], all: bool) -> Result<()> {
    let path = notifications_path(ctx).await?;
    let inbox = fetch(ctx, &path, Tab::Inbox, None).await?;
    let targets: Vec<String> = if all {
        inbox
            .notifications
            .iter()
            .filter(|n| {
                action == Action::Archive || n.get("is_read").and_then(Value::as_bool) != Some(true)
            })
            .map(|n| str_field(n, "id", "").to_string())
            .collect()
    } else {
        let mut known = inbox.notifications;
        known.extend(fetch(ctx, &path, Tab::Archived, None).await?.notifications);
        check_ids(ids, &known)?;
        ids.to_vec()
    };
    if !targets.is_empty() {
        let body = if all {
            json!({})
        } else {
            json!({"ids": targets})
        };
        ctx.send(
            Method::POST,
            &format!("{path}/{}", action.endpoint(all)),
            Some(body),
        )
        .await?;
    }
    if ctx.json {
        print_json(&json!({ action.key(): targets }));
        return Ok(());
    }
    if targets.is_empty() {
        println!(
            "Nothing to do: no notification is left to be {}.",
            action.done()
        );
        return Ok(());
    }
    for id in &targets {
        println!("{} {}", action.done(), term_safe_line(id));
    }
    Ok(())
}
