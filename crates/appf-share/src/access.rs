use appf_core::client::path_segment;
use appf_core::ctx::is_uuid;
use appf_core::output::{print_json, print_table, str_field};
use appf_core::web_link::page_link;
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

use crate::inbox::{fetch_all, notification_when};
use crate::print_done;

pub fn page_of(target: &str) -> Result<(Option<String>, String)> {
    let target = target.trim();
    if is_uuid(target) {
        return Ok((None, target.to_string()));
    }
    let after_app = target
        .split_once("/app/")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    let mut parts = after_app.split(['/', '?', '#']);
    match (parts.next(), parts.next()) {
        (Some(ws), Some(view)) if is_uuid(ws) && is_uuid(view) => {
            Ok((Some(ws.to_string()), view.to_string()))
        }
        _ => Err(Error::Validation(format!(
            "{target:?} is neither a view id nor the link of a page (…/app/WORKSPACE_ID/VIEW_ID)."
        ))),
    }
}

pub fn request_id_of(target: &str) -> Result<String> {
    let target = target.trim();
    let id = match target.split_once("request_id") {
        Some((_, rest)) => rest
            .trim_start_matches("&#x3D;")
            .trim_start_matches("%3D")
            .trim_start_matches('=')
            .split(['&', '#'])
            .next()
            .unwrap_or_default(),
        None => target,
    };
    if is_uuid(id) {
        return Ok(id.to_string());
    }
    Err(Error::Validation(format!(
        "{target:?} is neither a request id nor the Approve link of an access request email (…/app/approve-request?request_id=ID)."
    )))
}

pub async fn access_request(ctx: &Ctx, target: &str) -> Result<()> {
    let (linked_ws, view_id) = page_of(target)?;
    let ws = match linked_ws {
        Some(ws) => ws,
        None => ctx.workspace_id().await?,
    };
    let made = ctx
        .send(
            Method::POST,
            "/api/access-request",
            Some(json!({"workspace_id": ws, "view_id": view_id})),
        )
        .await?;
    print_done(
        ctx,
        &made,
        &[format!(
            "asked for access to {view_id}; the owner of the workspace gets an email to approve it (request {})",
            str_field(&made, "request_id", "-")
        )],
    );
    Ok(())
}

pub fn is_access_request(notification: &Value) -> bool {
    str_field(notification, "type", "") == "access_request"
}

pub fn request_rows(notifications: &[Value]) -> Vec<Vec<String>> {
    notifications
        .iter()
        .filter(|n| is_access_request(n))
        .map(|n| {
            let metadata = n.get("metadata").unwrap_or(&Value::Null);
            let from = match str_field(metadata, "requester_name", "") {
                "" => str_field(metadata, "actor_name", ""),
                name => name,
            };
            vec![
                notification_when(n),
                from.to_string(),
                str_field(n, "view_id", "").to_string(),
                str_field(metadata, "page_name", "").to_string(),
            ]
        })
        .collect()
}

pub async fn access_list(ctx: &Ctx) -> Result<()> {
    let notifications = fetch_all(ctx).await?;
    let requests: Vec<Value> = notifications
        .into_iter()
        .filter(is_access_request)
        .collect();
    if ctx.json {
        print_json(&json!(requests));
        return Ok(());
    }
    if requests.is_empty() {
        println!("(no access requests)");
        return Ok(());
    }
    print_table(
        &["WHEN", "FROM", "VIEW ID", "PAGE"],
        &request_rows(&requests),
    );
    Ok(())
}

pub fn status_word(status: i64) -> &'static str {
    match status {
        0 => "pending",
        1 => "approved",
        2 => "declined",
        _ => "unknown",
    }
}

pub async fn access_approve(ctx: &Ctx, target: &str) -> Result<()> {
    let id = request_id_of(target)?;
    let path = format!("/api/access-request/{}", path_segment(&id)?);
    let info = ctx.get(&path, &[]).await?;
    let status = info.get("status").and_then(Value::as_i64).unwrap_or(-1);
    if status != 0 {
        return Err(Error::Validation(format!(
            "Access request {id} is already {}.",
            status_word(status)
        )));
    }
    ctx.send(
        Method::POST,
        &format!("{path}/approve"),
        Some(json!({"is_approved": true})),
    )
    .await?;
    let requester = info.get("requester").unwrap_or(&Value::Null);
    let view = info.get("view").unwrap_or(&Value::Null);
    let view_id = str_field(view, "view_id", "");
    let ws = info
        .get("workspace")
        .map(|w| str_field(w, "workspace_id", ""))
        .unwrap_or_default();
    let link = page_link(&ctx.client.base_url().await, ws, view_id);
    print_done(
        ctx,
        &json!({
            "request_id": id,
            "approved": true,
            "email": str_field(requester, "email", ""),
            "view_id": view_id,
            "url": link,
        }),
        &[format!(
            "approved: {} can now open {} ({view_id})",
            str_field(requester, "email", ""),
            str_field(view, "name", "")
        )],
    );
    Ok(())
}
