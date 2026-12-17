use appf_core::client::path_segment;
use appf_core::output::{print_json, print_table, str_field};
use appf_core::web_link::invite_link;
use appf_core::{Ctx, Method, Result};
use clap::ValueEnum;
use serde_json::{json, Value};

use crate::{check_emails, needs_yes, print_done};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Role {
    #[value(help = "Sees the public spaces and every page shared with the workspace")]
    Member,
    #[value(help = "Sees only the pages shared with them")]
    Guest,
}

impl Role {
    pub fn server_name(self) -> &'static str {
        match self {
            Role::Member => "Member",
            Role::Guest => "Guest",
        }
    }
}

pub async fn members_list(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let members = ctx
        .get(
            &format!("/api/workspace/{}/member", path_segment(&ws)?),
            &[("include_pending", "true".into())],
        )
        .await?;
    if ctx.json {
        print_json(&members);
        return Ok(());
    }
    print_table(
        &["EMAIL", "ROLE", "JOINED", "NAME"],
        &members_rows(&members),
    );
    Ok(())
}

pub fn members_rows(members: &Value) -> Vec<Vec<String>> {
    members
        .as_array()
        .into_iter()
        .flatten()
        .map(|member| {
            let joined =
                if member.get("is_pending_invitation").and_then(Value::as_bool) == Some(true) {
                    "pending".to_string()
                } else {
                    str_field(member, "joined_at", "-")
                        .split('T')
                        .next()
                        .unwrap_or("-")
                        .to_string()
                };
            vec![
                str_field(member, "email", "").to_string(),
                str_field(member, "role", "").to_string(),
                joined,
                str_field(member, "name", "").to_string(),
            ]
        })
        .collect()
}

pub async fn member_invite(ctx: &Ctx, emails: &[String]) -> Result<()> {
    let emails = check_emails(emails)?;
    let ws = ctx.workspace_id().await?;
    let body: Vec<Value> = emails
        .iter()
        .map(|email| json!({"email": email, "role": Role::Member.server_name()}))
        .collect();
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{}/invite", path_segment(&ws)?),
        Some(Value::Array(body)),
    )
    .await?;
    print_done(
        ctx,
        &json!({"invited": emails, "role": Role::Member.server_name()}),
        &[format!("invited {} to the workspace", emails.join(", "))],
    );
    Ok(())
}

pub async fn member_role(ctx: &Ctx, email: &str, role: Role) -> Result<()> {
    let email = check_emails(&[email.to_string()])?.remove(0);
    let ws = ctx.workspace_id().await?;
    ctx.send(
        Method::PUT,
        &format!("/api/workspace/{}/member", path_segment(&ws)?),
        Some(json!({"email": email, "role": role.server_name()})),
    )
    .await?;
    print_done(
        ctx,
        &json!({"email": email, "role": role.server_name()}),
        &[format!(
            "{email} is now a {}",
            role.server_name().to_lowercase()
        )],
    );
    Ok(())
}

pub async fn member_remove(ctx: &Ctx, emails: &[String], yes: bool) -> Result<()> {
    let emails = check_emails(emails)?;
    needs_yes(
        yes,
        "They leave the workspace and lose access to all its pages.",
    )?;
    let ws = ctx.workspace_id().await?;
    ctx.send(
        Method::DELETE,
        &format!("/api/workspace/{}/member", path_segment(&ws)?),
        Some(json!(emails)),
    )
    .await?;
    print_done(
        ctx,
        &json!({"removed": emails}),
        &[format!("removed {} from the workspace", emails.join(", "))],
    );
    Ok(())
}

pub async fn member_link(ctx: &Ctx, new: bool) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let path = format!("/api/workspace/{}/invite-code", path_segment(&ws)?);
    let mut code = if new {
        None
    } else {
        code_of(&ctx.get(&path, &[]).await?)
    };
    if code.is_none() {
        let made = ctx
            .send(
                Method::POST,
                &path,
                Some(json!({"validity_period_hours": null})),
            )
            .await?;
        code = code_of(&made);
    }
    let code =
        code.ok_or_else(|| appf_core::Error::Other("The server sent no invite code.".into()))?;
    let link = invite_link(&ctx.client.base_url().await, &code);
    print_done(
        ctx,
        &json!({"code": code, "url": link}),
        std::slice::from_ref(&link),
    );
    Ok(())
}

fn code_of(value: &Value) -> Option<String> {
    value
        .get("code")
        .and_then(Value::as_str)
        .filter(|code| !code.is_empty())
        .map(str::to_string)
}
