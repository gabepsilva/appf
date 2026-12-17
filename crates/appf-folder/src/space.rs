use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Map, Value};

use crate::look::{icon_parts, IconColor};
use crate::tree::layout_word;

pub enum SpaceLook<'a> {
    Icon(&'a str, Option<IconColor>),
    Color(IconColor),
    Remove,
}

pub fn space_change(look: &SpaceLook<'_>) -> Result<Value> {
    let mut body = Map::new();
    match look {
        SpaceLook::Icon(name, color) => {
            icon_parts(name)?;
            body.insert("space_icon".into(), json!(name));
            if let Some(color) = color {
                body.insert("space_icon_color".into(), json!(color.code()));
            }
        }
        SpaceLook::Color(color) => {
            body.insert("space_icon_color".into(), json!(color.code()));
        }
        SpaceLook::Remove => {
            body.insert("space_icon".into(), json!(""));
            body.insert("space_icon_color".into(), json!(""));
        }
    }
    Ok(Value::Object(body))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum SpaceAccess {
    #[value(help = "Everyone in the workspace can open it")]
    Public,
    #[value(help = "Only you can open it")]
    Private,
}

impl SpaceAccess {
    fn word(self) -> &'static str {
        match self {
            SpaceAccess::Public => "public",
            SpaceAccess::Private => "private",
        }
    }
}

pub fn new_space_permission(access: SpaceAccess) -> Value {
    json!({
        "visibility": access.word(),
        "owner_access_level": 50,
        "member_default_access_level": 30,
        "everyone_else_access_level": null,
        "invite_policy": "owners_only",
        "sidebar_edit_policy": "owners_only",
        "invite_link_enabled": false,
        "security": {"disable_guests": false, "disable_public_links": false, "disable_export": false},
    })
}

pub fn new_space_body(
    name: &str,
    icon: Option<&str>,
    color: Option<IconColor>,
    access: SpaceAccess,
) -> Result<Value> {
    if name.trim().is_empty() {
        return Err(Error::Validation(
            "The name of a space cannot be empty.".into(),
        ));
    }
    if let Some(icon) = icon {
        icon_parts(icon)?;
    }
    let color = match (icon, color) {
        (Some(_), color) => color.unwrap_or(IconColor::Purple).code(),
        (None, _) => "",
    };
    Ok(json!({
        "name": name,
        "space_icon": icon.unwrap_or(""),
        "space_icon_color": color,
        "permission": new_space_permission(access),
    }))
}

pub fn permission_with_access(permission: &Value, access: SpaceAccess) -> Result<Value> {
    let mut permission = permission.clone();
    let Some(fields) = permission.as_object_mut() else {
        return Err(Error::Other(
            "The server sent no access settings for this space.".into(),
        ));
    };
    fields.insert("visibility".into(), json!(access.word()));
    Ok(permission)
}

pub fn space_look_text(extra: &Value) -> String {
    let icon = str_field(extra, "space_icon", "");
    let code = str_field(extra, "space_icon_color", "");
    let color = IconColor::named_by_code(code).map_or(code, |color| color.name());
    let text = match (icon, color) {
        ("", "") => "-".to_string(),
        ("", color) => format!("- {color}"),
        (icon, color) => format!("{icon} {color}"),
    };
    text.trim_end().to_string()
}

pub async fn space_group(ctx: &Ctx, cmd: appf_share::SpaceGroupCmd) -> Result<()> {
    use appf_share::SpaceGroupCmd;
    let space = match &cmd {
        SpaceGroupCmd::List { space }
        | SpaceGroupCmd::Add { space, .. }
        | SpaceGroupCmd::Rm { space, .. } => space,
    };
    let (ws, node) = find_space(ctx, space).await?;
    let id = str_field(&node, "view_id", "");
    let name = str_field(&node, "name", "");
    match &cmd {
        SpaceGroupCmd::List { .. } => appf_share::space_groups_list(ctx, &ws, id).await,
        SpaceGroupCmd::Add {
            group, role, yes, ..
        } => appf_share::space_group_add(ctx, &ws, id, name, group, *role, *yes).await,
        SpaceGroupCmd::Rm { group, yes, .. } => {
            appf_share::space_group_remove(ctx, &ws, id, name, group, *yes).await
        }
    }
}

async fn find_space(ctx: &Ctx, path: &str) -> Result<(String, Value)> {
    let ws = ctx.workspace_id().await?;
    let node = ctx.resolve_path(&ws, Some(path)).await?;
    if layout_word(&node) != "space" {
        return Err(Error::Validation(format!(
            "'{}' is a {}, not a space. `appf space list` lists the spaces.",
            term_safe_line(path),
            layout_word(&node)
        )));
    }
    Ok((ws, node))
}

async fn space_ids(ctx: &Ctx, ws: &str) -> Result<Vec<String>> {
    let data = ctx.get(&format!("/api/workspace/{ws}/spaces"), &[]).await?;
    Ok(data
        .get("spaces")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|space| str_field(space, "space_id", "").to_string())
        .collect())
}

fn print_space(ctx: &Ctx, value: &Value, line: &str) {
    if ctx.json {
        print_json(value);
    } else {
        println!("{}", term_safe_line(line));
    }
}

pub async fn space_create(
    ctx: &Ctx,
    name: &str,
    icon: Option<&str>,
    color: Option<IconColor>,
    access: SpaceAccess,
) -> Result<()> {
    let body = new_space_body(name, icon, color, access)?;
    let ws = ctx.workspace_id().await?;
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/spaces"),
            Some(body),
        )
        .await?;
    let id = str_field(&data, "view_id", "");
    if id.is_empty() {
        return Err(Error::Other(
            "The server made no space, or sent no id for it.".into(),
        ));
    }
    print_space(
        ctx,
        &json!({"view_id": id, "name": name, "access": access.word()}),
        id,
    );
    Ok(())
}

pub async fn space_duplicate(ctx: &Ctx, path: &str) -> Result<()> {
    let (ws, node) = find_space(ctx, path).await?;
    let id = str_field(&node, "view_id", "").to_string();
    let before = space_ids(ctx, &ws).await?;
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{ws}/page-view/{id}/duplicate"),
        Some(json!({})),
    )
    .await?;
    let copies: Vec<String> = space_ids(ctx, &ws)
        .await?
        .into_iter()
        .filter(|space| !before.contains(space))
        .collect();
    let line = match copies.as_slice() {
        [copy] => copy.clone(),
        _ => format!(
            "duplicated space {} ({id}); the copy is named \"{} (Copy)\"",
            str_field(&node, "name", ""),
            str_field(&node, "name", "")
        ),
    };
    print_space(ctx, &json!({"source": id, "copies": copies}), &line);
    Ok(())
}

pub async fn space_delete(ctx: &Ctx, path: &str, yes: bool) -> Result<()> {
    let (ws, node) = find_space(ctx, path).await?;
    let id = str_field(&node, "view_id", "").to_string();
    let name = str_field(&node, "name", "");
    if !yes {
        return Err(Error::Validation(format!(
            "Deleting space '{}' ({id}) moves it and every page in it to the trash. Add --yes to do it.",
            term_safe_line(name)
        )));
    }
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{ws}/page-view/{id}/move-to-trash"),
        None,
    )
    .await?;
    print_space(
        ctx,
        &json!({"view_id": id, "status": "trashed"}),
        &format!(
            "moved space {name} ({id}) and its pages to the trash; `appf page restore {id}` brings it back"
        ),
    );
    Ok(())
}

pub async fn space_access(ctx: &Ctx, path: &str, access: SpaceAccess, yes: bool) -> Result<()> {
    let (ws, node) = find_space(ctx, path).await?;
    let id = str_field(&node, "view_id", "").to_string();
    let name = str_field(&node, "name", "");
    if access == SpaceAccess::Private && !yes {
        return Err(Error::Validation(format!(
            "Making space '{}' ({id}) private takes it away from everyone else in the workspace. Add --yes to do it.",
            term_safe_line(name)
        )));
    }
    let current = ctx
        .get(&format!("/api/workspace/{ws}/spaces/{id}/permission"), &[])
        .await?;
    let permission =
        permission_with_access(current.get("permission").unwrap_or(&Value::Null), access)?;
    ctx.send(
        Method::PATCH,
        &format!("/api/workspace/{ws}/spaces/{id}"),
        Some(json!({"permission": permission})),
    )
    .await?;
    print_space(
        ctx,
        &json!({"view_id": id, "access": access.word()}),
        &format!("space {name} ({id}): {}", access.word()),
    );
    Ok(())
}

pub async fn space_look(ctx: &Ctx, path: &str, look: SpaceLook<'_>) -> Result<()> {
    let body = space_change(&look)?;
    let (ws, node) = find_space(ctx, path).await?;
    let id = str_field(&node, "view_id", "").to_string();
    ctx.send(
        Method::PATCH,
        &format!("/api/workspace/{ws}/spaces/{id}"),
        Some(body.clone()),
    )
    .await?;
    let mut extra = node.get("extra").cloned().unwrap_or_else(|| json!({}));
    if let (Some(extra), Some(changed)) = (extra.as_object_mut(), body.as_object()) {
        extra.extend(changed.clone());
    }
    if ctx.json {
        print_json(
            &json!({"view_id": id, "space_icon": extra["space_icon"], "space_icon_color": extra["space_icon_color"]}),
        );
    } else {
        println!(
            "{}",
            term_safe_line(&format!(
                "space {} ({id}): {}",
                str_field(&node, "name", ""),
                space_look_text(&extra)
            ))
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_is_sent_by_its_name_with_the_colour_only_when_given() {
        let body = space_change(&SpaceLook::Icon("map_travel/airplane", None)).unwrap();
        assert_eq!(body, json!({"space_icon": "map_travel/airplane"}));
        let body = space_change(&SpaceLook::Icon(
            "map_travel/airplane",
            Some(IconColor::Green),
        ))
        .unwrap();
        assert_eq!(
            body,
            json!({"space_icon": "map_travel/airplane", "space_icon_color": "0xFF2AC985"})
        );
    }

    #[test]
    fn a_colour_alone_and_a_removal_are_sent_as_the_web_app_sends_them() {
        let body = space_change(&SpaceLook::Color(IconColor::Blue)).unwrap();
        assert_eq!(body, json!({"space_icon_color": "0xFF409BF8"}));
        let body = space_change(&SpaceLook::Remove).unwrap();
        assert_eq!(body, json!({"space_icon": "", "space_icon_color": ""}));
    }

    #[test]
    fn a_name_that_is_not_group_slash_icon_is_refused() {
        assert!(space_change(&SpaceLook::Icon("airplane", None)).is_err());
        assert!(space_change(&SpaceLook::Icon("a/b c", None)).is_err());
    }

    #[test]
    fn a_new_space_is_sent_as_the_create_space_window_sends_it() {
        let body = new_space_body(
            "Team",
            Some("map_travel/airplane"),
            Some(IconColor::Green),
            SpaceAccess::Private,
        )
        .unwrap();
        assert_eq!(body["name"], "Team");
        assert_eq!(body["space_icon"], "map_travel/airplane");
        assert_eq!(body["space_icon_color"], "0xFF2AC985");
        assert_eq!(body["permission"]["visibility"], "private");
        assert_eq!(body["permission"]["owner_access_level"], 50);
        assert_eq!(body["permission"]["member_default_access_level"], 30);
        assert_eq!(body["permission"]["invite_policy"], "owners_only");
    }

    #[test]
    fn a_new_space_without_an_icon_has_no_colour_and_an_icon_alone_is_purple() {
        let plain = new_space_body("Team", None, None, SpaceAccess::Public).unwrap();
        assert_eq!(plain["space_icon"], "");
        assert_eq!(plain["space_icon_color"], "");
        assert_eq!(plain["permission"]["visibility"], "public");
        let icon = new_space_body(
            "Team",
            Some("map_travel/airplane"),
            None,
            SpaceAccess::Public,
        )
        .unwrap();
        assert_eq!(icon["space_icon_color"], "0xFFA34AFD");
    }

    #[test]
    fn a_space_needs_a_name_and_a_well_formed_icon() {
        assert!(new_space_body(" ", None, None, SpaceAccess::Public).is_err());
        assert!(new_space_body("Team", Some("airplane"), None, SpaceAccess::Public).is_err());
    }

    #[test]
    fn a_change_of_access_keeps_the_other_settings_of_the_space() {
        let current = json!({"visibility": "public", "invite_policy": "members_and_owners",
            "security": {"disable_export": true}});
        let changed = permission_with_access(&current, SpaceAccess::Private).unwrap();
        assert_eq!(
            changed,
            json!({"visibility": "private", "invite_policy": "members_and_owners",
                "security": {"disable_export": true}})
        );
        assert!(permission_with_access(&Value::Null, SpaceAccess::Public).is_err());
    }

    #[test]
    fn the_look_of_a_space_names_its_icon_and_colour() {
        let extra =
            json!({"space_icon": "interface_essential/home-3", "space_icon_color": "0xFFA34AFD"});
        assert_eq!(space_look_text(&extra), "interface_essential/home-3 purple");
        assert_eq!(space_look_text(&json!({})), "-");
        assert_eq!(
            space_look_text(
                &json!({"space_icon": "space_icon_2", "space_icon_color": "0xFF123456"})
            ),
            "space_icon_2 0xFF123456"
        );
    }
}
