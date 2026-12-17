use appf_core::client::path_segment;
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::web_link::page_link;
use appf_core::{Ctx, Method, Result};
use clap::ValueEnum;
use serde_json::{json, Value};

use crate::groups::shared_group_rows;
use crate::{check_emails, needs_yes, print_done};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Access {
    #[value(help = "Can view")]
    View,
    #[value(help = "Can comment")]
    Comment,
    #[value(help = "Can edit")]
    Edit,
    #[value(help = "Full access: can edit and share")]
    Full,
}

impl Access {
    pub fn level(self) -> i64 {
        match self {
            Access::View => 10,
            Access::Comment => 20,
            Access::Edit => 30,
            Access::Full => 50,
        }
    }
}

pub fn access_label(level: i64) -> String {
    match level {
        50 => "full access".into(),
        30 => "can edit".into(),
        20 => "can comment".into(),
        10 => "can view".into(),
        other => format!("access level {other}"),
    }
}

pub async fn share_list(ctx: &Ctx, path: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let details = ctx
        .get(
            &format!(
                "/api/sharing/workspace/{}/access-details/v2",
                path_segment(&ws)?
            ),
            &[("type", "page".into()), ("page_id", id.clone())],
        )
        .await?;
    let permission = space_permission(ctx, &ws, &id).await?;
    let workspace_name = workspace_name(ctx, &ws).await?;
    let general = general_access(permission.as_ref(), &workspace_name);
    let people = details
        .get("shared_with")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if ctx.json {
        print_json(&json!({
            "view_id": id,
            "general_access": general,
            "shared_with": people,
            "groups": details.get("groups").cloned().unwrap_or(json!([])),
        }));
        return Ok(());
    }
    println!(
        "{}",
        term_safe_line(&format!(
            "general access: {}",
            str_field(&general, "text", "")
        ))
    );
    let rows: Vec<Vec<String>> = people
        .iter()
        .map(|person| {
            let pending = person.get("pending_invitation").and_then(Value::as_bool) == Some(true);
            vec![
                str_field(person, "email", "").to_string(),
                access_label(
                    person
                        .get("access_level")
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                ),
                str_field(person, "role", "").to_string(),
                if pending { "pending" } else { "" }.to_string(),
                str_field(person, "name", "").to_string(),
            ]
        })
        .collect();
    print_table(&["EMAIL", "ACCESS", "ROLE", "INVITE", "NAME"], &rows);
    let groups = details
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !groups.is_empty() {
        println!();
        print_table(
            &["GROUP", "ACCESS", "MEMBERS"],
            &shared_group_rows(&groups, false),
        );
    }
    Ok(())
}

pub fn general_access(space_permission: Option<&Value>, workspace_name: &str) -> Value {
    let anyone = |level: i64| {
        json!({
            "anyone_in_workspace": true,
            "access_level": level,
            "text": format!("anyone at {workspace_name}: {}", access_label(level)),
        })
    };
    let restricted = json!({
        "anyone_in_workspace": false,
        "text": "restricted, only the people below can open it",
    });
    let Some(permission) = space_permission else {
        return anyone(50);
    };
    match str_field(permission, "visibility", "") {
        "public" => anyone(
            permission
                .get("member_default_access_level")
                .and_then(Value::as_i64)
                .unwrap_or(30),
        ),
        "custom" => match permission.get("everyone_else_access_level") {
            None => anyone(10),
            Some(level) => level.as_i64().map_or(restricted, anyone),
        },
        _ => restricted,
    }
}

pub fn space_of(root: &Value, view_id: &str) -> Option<String> {
    let mut chain = Vec::new();
    if !path_to(root, view_id, &mut chain) {
        return None;
    }
    chain
        .iter()
        .find(|view| {
            let flag = |key: &str| {
                view.get(key).and_then(Value::as_bool) == Some(true)
                    || view
                        .get("extra")
                        .and_then(|extra| extra.get(key))
                        .and_then(Value::as_bool)
                        == Some(true)
            };
            flag("is_space") && !flag("is_hidden_space")
        })
        .map(|view| str_field(view, "view_id", "").to_string())
}

fn path_to<'a>(node: &'a Value, view_id: &str, chain: &mut Vec<&'a Value>) -> bool {
    chain.push(node);
    if node.get("view_id").and_then(Value::as_str) == Some(view_id) {
        return true;
    }
    for child in node
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if path_to(child, view_id, chain) {
            return true;
        }
    }
    chain.pop();
    false
}

async fn space_permission(ctx: &Ctx, ws: &str, view_id: &str) -> Result<Option<Value>> {
    let root = ctx.folder_tree(ws).await?;
    let Some(space) = space_of(&root, view_id) else {
        return Ok(None);
    };
    let answer = ctx
        .get(
            &format!(
                "/api/workspace/{}/spaces/{}/permission",
                path_segment(ws)?,
                path_segment(&space)?
            ),
            &[],
        )
        .await?;
    Ok(answer.get("permission").cloned())
}

async fn workspace_name(ctx: &Ctx, ws: &str) -> Result<String> {
    let workspace = ctx.resolve_workspace(ws).await?;
    Ok(str_field(&workspace, "workspace_name", "the workspace").to_string())
}

pub async fn share_add(ctx: &Ctx, path: &str, emails: &[String], access: Access) -> Result<()> {
    let emails = check_emails(emails)?;
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    ctx.send(
        Method::PUT,
        &format!("/api/sharing/workspace/{}/view", path_segment(&ws)?),
        Some(json!({"view_id": id, "emails": emails, "access_level": access.level()})),
    )
    .await?;
    let label = access_label(access.level());
    print_done(
        ctx,
        &json!({"view_id": id, "emails": emails, "access_level": access.level()}),
        &[format!("shared {id} with {}: {label}", emails.join(", "))],
    );
    Ok(())
}

pub async fn share_remove(ctx: &Ctx, path: &str, emails: &[String], yes: bool) -> Result<()> {
    let emails = check_emails(emails)?;
    needs_yes(yes, "They lose their access to the page.")?;
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    ctx.send(
        Method::POST,
        &format!(
            "/api/sharing/workspace/{}/view/{}/revoke-access",
            path_segment(&ws)?,
            path_segment(&id)?
        ),
        Some(json!({"emails": emails})),
    )
    .await?;
    print_done(
        ctx,
        &json!({"view_id": id, "removed": emails}),
        &[format!(
            "removed the access of {} to {id}",
            emails.join(", ")
        )],
    );
    Ok(())
}

pub async fn share_link(ctx: &Ctx, path: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let link = page_link(&ctx.client.base_url().await, &ws, &id);
    print_done(
        ctx,
        &json!({"view_id": id, "url": link}),
        std::slice::from_ref(&link),
    );
    Ok(())
}
