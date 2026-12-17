use appf_core::client::path_segment;
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use clap::ValueEnum;
use serde_json::{json, Value};

use crate::share::{access_label, Access};
use crate::{check_emails, needs_yes, print_done};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SpaceRole {
    #[value(help = "Has the access the space gives its members")]
    Member,
    #[value(help = "Full access, and can manage the space")]
    Owner,
}

impl SpaceRole {
    pub fn server_name(self) -> &'static str {
        match self {
            SpaceRole::Member => "member",
            SpaceRole::Owner => "owner",
        }
    }

    pub fn access_level(self, space_permission: &Value) -> i64 {
        match self {
            SpaceRole::Owner => 50,
            SpaceRole::Member => space_permission
                .get("member_default_access_level")
                .and_then(Value::as_i64)
                .unwrap_or(10),
        }
    }
}

fn groups_path(ws: &str) -> Result<String> {
    Ok(format!("/api/workspace/{}/groups", path_segment(ws)?))
}

async fn all_groups(ctx: &Ctx, ws: &str) -> Result<Vec<Value>> {
    let answer = ctx.get(&groups_path(ws)?, &[]).await?;
    Ok(answer
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

pub fn find_group(groups: &[Value], wanted: &str) -> Result<Value> {
    let wanted = wanted.trim();
    let by = |same: &dyn Fn(&str, &str) -> bool| -> Vec<&Value> {
        groups
            .iter()
            .filter(|group| {
                same(str_field(group, "group_id", ""), wanted)
                    || same(str_field(group, "name", ""), wanted)
            })
            .collect()
    };
    let mut found = by(&|have, want| have == want);
    if found.is_empty() {
        found = by(&|have, want| have.to_lowercase() == want.to_lowercase());
    }
    match found.as_slice() {
        [group] => Ok((*group).clone()),
        [] => Err(Error::Validation(format!(
            "No group named {}. `appf groups list` lists them.",
            term_safe_line(&format!("{wanted:?}"))
        ))),
        _ => Err(Error::Validation(format!(
            "More than one group is named {}. Give the group id; `appf groups list` shows it.",
            term_safe_line(&format!("{wanted:?}"))
        ))),
    }
}

async fn group(ctx: &Ctx, ws: &str, wanted: &str) -> Result<(String, Value)> {
    let group = find_group(&all_groups(ctx, ws).await?, wanted)?;
    let id = str_field(&group, "group_id", "").to_string();
    Ok((id, group))
}

pub fn group_rows(groups: &[Value]) -> Vec<Vec<String>> {
    groups
        .iter()
        .map(|group| {
            vec![
                str_field(group, "group_id", "").to_string(),
                count(group, "member_count"),
                count(group, "associated_space_count"),
                str_field(group, "name", "").to_string(),
            ]
        })
        .collect()
}

fn count(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_i64)
        .map_or("-".into(), |n| n.to_string())
}

pub async fn groups_list(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let groups = all_groups(ctx, &ws).await?;
    if ctx.json {
        print_json(&json!(groups));
        return Ok(());
    }
    if groups.is_empty() {
        println!("(no groups)");
        return Ok(());
    }
    print_table(&["ID", "MEMBERS", "SPACES", "NAME"], &group_rows(&groups));
    Ok(())
}

fn check_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::Validation("A group needs a name.".into()));
    }
    Ok(name.to_string())
}

pub async fn group_create(ctx: &Ctx, name: &str) -> Result<()> {
    let name = check_name(name)?;
    let ws = ctx.workspace_id().await?;
    let groups = all_groups(ctx, &ws).await?;
    if groups
        .iter()
        .any(|group| str_field(group, "name", "") == name)
    {
        return Err(Error::Validation(format!(
            "A group named {} already exists.",
            term_safe_line(&format!("{name:?}"))
        )));
    }
    let made = ctx
        .send(
            Method::POST,
            &groups_path(&ws)?,
            Some(json!({"name": name})),
        )
        .await?;
    let id = str_field(&made, "group_id", "").to_string();
    print_done(ctx, &made, &[format!("{id} {name}")]);
    Ok(())
}

pub async fn group_rename(ctx: &Ctx, wanted: &str, name: &str) -> Result<()> {
    let name = check_name(name)?;
    let ws = ctx.workspace_id().await?;
    let (id, _) = group(ctx, &ws, wanted).await?;
    let changed = ctx
        .send(
            Method::PATCH,
            &format!("{}/{}", groups_path(&ws)?, path_segment(&id)?),
            Some(json!({"name": name})),
        )
        .await?;
    print_done(ctx, &changed, &[format!("renamed group {id} to {name}")]);
    Ok(())
}

pub async fn group_delete(ctx: &Ctx, wanted: &str, yes: bool) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let (id, found) = group(ctx, &ws, wanted).await?;
    needs_yes(
        yes,
        "The group is deleted, and its members lose the access it gave them.",
    )?;
    ctx.send(
        Method::DELETE,
        &format!("{}/{}", groups_path(&ws)?, path_segment(&id)?),
        None,
    )
    .await?;
    let name = str_field(&found, "name", "");
    print_done(
        ctx,
        &json!({"deleted": id, "name": name}),
        &[format!("deleted group {id} {name}")],
    );
    Ok(())
}

fn members_path(ws: &str, group_id: &str) -> Result<String> {
    Ok(format!(
        "{}/{}/members",
        groups_path(ws)?,
        path_segment(group_id)?
    ))
}

async fn group_people(ctx: &Ctx, ws: &str, group_id: &str) -> Result<Vec<Value>> {
    let answer = ctx.get(&members_path(ws, group_id)?, &[]).await?;
    Ok(answer
        .get("members")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

pub async fn group_members(ctx: &Ctx, wanted: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let (id, _) = group(ctx, &ws, wanted).await?;
    let people = group_people(ctx, &ws, &id).await?;
    if ctx.json {
        print_json(&json!(people));
        return Ok(());
    }
    if people.is_empty() {
        println!("(no members)");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = people
        .iter()
        .map(|person| {
            vec![
                str_field(person, "email", "").to_string(),
                str_field(person, "name", "").to_string(),
            ]
        })
        .collect();
    print_table(&["EMAIL", "NAME"], &rows);
    Ok(())
}

pub fn uid_of(people: &[Value], email: &str) -> Option<Value> {
    people
        .iter()
        .find(|person| str_field(person, "email", "").eq_ignore_ascii_case(email))
        .and_then(|person| person.get("uid"))
        .filter(|uid| uid.is_i64() || uid.is_u64())
        .cloned()
}

pub async fn group_add(ctx: &Ctx, wanted: &str, emails: &[String]) -> Result<()> {
    let emails = check_emails(emails)?;
    let ws = ctx.workspace_id().await?;
    let (id, found) = group(ctx, &ws, wanted).await?;
    let members = ctx
        .get(
            &format!("/api/workspace/{}/member", path_segment(&ws)?),
            &[],
        )
        .await?;
    let members = members.as_array().cloned().unwrap_or_default();
    let uids = emails
        .iter()
        .map(|email| {
            uid_of(&members, email).ok_or_else(|| {
                Error::Validation(format!(
                    "{email} is not a member of the workspace. Only members can be in a group, not guests; `appf members list` lists them."
                ))
            })
        })
        .collect::<Result<Vec<Value>>>()?;
    for uid in uids {
        ctx.send(
            Method::POST,
            &members_path(&ws, &id)?,
            Some(json!({"uid": uid})),
        )
        .await?;
    }
    let name = str_field(&found, "name", "");
    print_done(
        ctx,
        &json!({"group_id": id, "added": emails}),
        &[format!("added {} to group {name}", emails.join(", "))],
    );
    Ok(())
}

pub async fn group_remove(ctx: &Ctx, wanted: &str, emails: &[String]) -> Result<()> {
    let emails = check_emails(emails)?;
    let ws = ctx.workspace_id().await?;
    let (id, found) = group(ctx, &ws, wanted).await?;
    let name = str_field(&found, "name", "");
    let people = group_people(ctx, &ws, &id).await?;
    let uids = emails
        .iter()
        .map(|email| {
            uid_of(&people, email).ok_or_else(|| {
                Error::Validation(format!(
                    "{email} is not in group {}. `appf groups members` lists them.",
                    term_safe_line(name)
                ))
            })
        })
        .collect::<Result<Vec<Value>>>()?;
    for uid in uids {
        ctx.send(
            Method::DELETE,
            &format!("{}/{uid}", members_path(&ws, &id)?),
            None,
        )
        .await?;
    }
    print_done(
        ctx,
        &json!({"group_id": id, "removed": emails}),
        &[format!("removed {} from group {name}", emails.join(", "))],
    );
    Ok(())
}

fn view_group_path(ws: &str, view_id: &str, group_id: &str) -> Result<String> {
    Ok(format!(
        "/api/workspace/{}/views/{}/group/{}",
        path_segment(ws)?,
        path_segment(view_id)?,
        path_segment(group_id)?
    ))
}

pub async fn share_groups_add(
    ctx: &Ctx,
    path: &str,
    wanted: &[String],
    access: Access,
) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let groups = all_groups(ctx, &ws).await?;
    let chosen = wanted
        .iter()
        .map(|name| find_group(&groups, name))
        .collect::<Result<Vec<Value>>>()?;
    let mut lines = Vec::new();
    let mut done = Vec::new();
    for group in chosen {
        let group_id = str_field(&group, "group_id", "");
        let granted = ctx
            .send(
                Method::POST,
                &view_group_path(&ws, &id, group_id)?,
                Some(json!({"access_level": access.level()})),
            )
            .await?;
        lines.push(format!(
            "shared {id} with group {}: {}",
            str_field(&group, "name", ""),
            access_label(access.level())
        ));
        done.push(granted);
    }
    print_done(ctx, &json!({"view_id": id, "groups": done}), &lines);
    Ok(())
}

pub async fn share_groups_remove(
    ctx: &Ctx,
    path: &str,
    wanted: &[String],
    yes: bool,
) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let groups = all_groups(ctx, &ws).await?;
    let chosen = wanted
        .iter()
        .map(|name| find_group(&groups, name))
        .collect::<Result<Vec<Value>>>()?;
    needs_yes(
        yes,
        "The members of the group lose the access it gave them to the page.",
    )?;
    let mut names = Vec::new();
    for group in &chosen {
        ctx.send(
            Method::DELETE,
            &view_group_path(&ws, &id, str_field(group, "group_id", ""))?,
            None,
        )
        .await?;
        names.push(str_field(group, "name", "").to_string());
    }
    print_done(
        ctx,
        &json!({"view_id": id, "removed_groups": names}),
        &[format!(
            "removed the access of group {} to {id}",
            names.join(", ")
        )],
    );
    Ok(())
}

pub fn shared_group_rows(groups: &[Value], with_role: bool) -> Vec<Vec<String>> {
    groups
        .iter()
        .map(|group| {
            let level = group.get("access_level").and_then(Value::as_i64);
            let mut row = vec![
                str_field(group, "name", "").to_string(),
                access_label(level.unwrap_or(0)),
            ];
            if with_role {
                row.push(str_field(group, "role", "").to_string());
            }
            row.push(count(group, "member_count"));
            row
        })
        .collect()
}

fn space_path(ws: &str, space_id: &str) -> Result<String> {
    Ok(format!(
        "/api/workspace/{}/spaces/{}",
        path_segment(ws)?,
        path_segment(space_id)?
    ))
}

async fn space_permission(ctx: &Ctx, ws: &str, space_id: &str) -> Result<Value> {
    let answer = ctx
        .get(&format!("{}/permission", space_path(ws, space_id)?), &[])
        .await?;
    Ok(answer.get("permission").cloned().unwrap_or(Value::Null))
}

pub fn check_custom_space(permission: &Value, space_name: &str) -> Result<()> {
    let visibility = str_field(permission, "visibility", "");
    if visibility == "custom" {
        return Ok(());
    }
    let shown = if visibility.is_empty() {
        "unknown"
    } else {
        visibility
    };
    Err(Error::Validation(format!(
        "Space {} has {shown} access. Only a space with custom access has its own people and groups; make it custom with `appf space access SPACE custom`.",
        term_safe_line(space_name)
    )))
}

async fn space_groups(ctx: &Ctx, ws: &str, space_id: &str) -> Result<Vec<Value>> {
    let answer = ctx
        .get(&format!("{}/group", space_path(ws, space_id)?), &[])
        .await?;
    Ok(answer
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

pub async fn space_groups_list(ctx: &Ctx, ws: &str, space_id: &str) -> Result<()> {
    let groups = space_groups(ctx, ws, space_id).await?;
    if ctx.json {
        print_json(&json!(groups));
        return Ok(());
    }
    if groups.is_empty() {
        println!("(no groups)");
        return Ok(());
    }
    print_table(
        &["GROUP", "ACCESS", "ROLE", "MEMBERS"],
        &shared_group_rows(&groups, true),
    );
    Ok(())
}

pub async fn space_group_add(
    ctx: &Ctx,
    ws: &str,
    space_id: &str,
    space_name: &str,
    wanted: &str,
    role: SpaceRole,
    yes: bool,
) -> Result<()> {
    let permission = space_permission(ctx, ws, space_id).await?;
    check_custom_space(&permission, space_name)?;
    let (group_id, found) = group(ctx, ws, wanted).await?;
    if role == SpaceRole::Owner {
        needs_yes(
            yes,
            "Everyone in the group can then manage the space, its members and its permissions.",
        )?;
    }
    let already = space_groups(ctx, ws, space_id)
        .await?
        .iter()
        .any(|g| str_field(g, "group_id", "") == group_id);
    let method = if already { Method::PATCH } else { Method::POST };
    let granted = ctx
        .send(
            method,
            &format!(
                "{}/group/{}",
                space_path(ws, space_id)?,
                path_segment(&group_id)?
            ),
            Some(json!({
                "role": role.server_name(),
                "access_level": role.access_level(&permission),
            })),
        )
        .await?;
    print_done(
        ctx,
        &granted,
        &[format!(
            "group {} is a {} of space {space_name}: {}",
            str_field(&found, "name", ""),
            role.server_name(),
            access_label(role.access_level(&permission))
        )],
    );
    Ok(())
}

pub async fn space_group_remove(
    ctx: &Ctx,
    ws: &str,
    space_id: &str,
    space_name: &str,
    wanted: &str,
    yes: bool,
) -> Result<()> {
    let permission = space_permission(ctx, ws, space_id).await?;
    check_custom_space(&permission, space_name)?;
    let (group_id, found) = group(ctx, ws, wanted).await?;
    needs_yes(
        yes,
        "The members of the group lose the access it gave them to the space.",
    )?;
    ctx.send(
        Method::DELETE,
        &format!(
            "{}/group/{}",
            space_path(ws, space_id)?,
            path_segment(&group_id)?
        ),
        None,
    )
    .await?;
    let name = str_field(&found, "name", "");
    print_done(
        ctx,
        &json!({"space_id": space_id, "removed_group": group_id}),
        &[format!("removed group {name} from space {space_name}")],
    );
    Ok(())
}
