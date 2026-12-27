use appf_core::icon::check_icon_is_listed;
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
    #[value(help = "The members and groups of the space get their access, everyone else another")]
    Custom,
    #[value(help = "Only you can open it")]
    Private,
}

impl SpaceAccess {
    fn word(self) -> &'static str {
        match self {
            SpaceAccess::Public => "public",
            SpaceAccess::Custom => "custom",
            SpaceAccess::Private => "private",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum SpaceLevel {
    #[value(help = "Full access: can manage the space and its members")]
    Full,
    #[value(help = "Can edit")]
    Edit,
    #[value(help = "Can view and comment")]
    Comment,
    #[value(help = "Can view")]
    View,
    #[value(help = "No access")]
    None,
}

impl SpaceLevel {
    fn value(self) -> Value {
        match self {
            SpaceLevel::Full => json!(50),
            SpaceLevel::Edit => json!(30),
            SpaceLevel::Comment => json!(20),
            SpaceLevel::View => json!(10),
            SpaceLevel::None => Value::Null,
        }
    }
}

pub fn level_text(level: &Value) -> &'static str {
    match level.as_i64() {
        Some(50) => "full access",
        Some(30) => "can edit",
        Some(20) => "can view and comment",
        Some(10) => "can view",
        Some(_) => "other",
        None => "no access",
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpaceLevels {
    pub members: Option<SpaceLevel>,
    pub others: Option<SpaceLevel>,
}

const EVERYONE_ELSE_IN_A_NEW_CUSTOM_SPACE: i64 = 10;

pub fn new_space_permission(access: SpaceAccess) -> Value {
    let everyone_else = match access {
        SpaceAccess::Custom => json!(EVERYONE_ELSE_IN_A_NEW_CUSTOM_SPACE),
        _ => Value::Null,
    };
    json!({
        "visibility": access.word(),
        "owner_access_level": 50,
        "member_default_access_level": 30,
        "everyone_else_access_level": everyone_else,
        "invite_policy": "owners_only",
        "sidebar_edit_policy": "owners_only",
        "invite_link_enabled": false,
        "security": {"disable_guests": false, "disable_public_links": false, "disable_export": false},
    })
}

fn need_a_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::Validation(
            "The name of a space cannot be empty.".into(),
        ));
    }
    Ok(())
}

pub fn new_space_body(
    name: &str,
    icon: Option<&str>,
    color: Option<IconColor>,
    access: SpaceAccess,
    levels: SpaceLevels,
) -> Result<Value> {
    need_a_name(name)?;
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
        "permission": permission_with_access(&new_space_permission(access), access, levels)?,
    }))
}

pub fn check_levels(access: SpaceAccess, levels: SpaceLevels, yes: bool) -> Result<()> {
    if access == SpaceAccess::Private && levels != SpaceLevels::default() {
        return Err(Error::Validation(
            "A private space has no levels to set: only you can open it.".into(),
        ));
    }
    if access == SpaceAccess::Public && levels.others.is_some() {
        return Err(Error::Validation(
            "--others is for a custom space: in a public space everyone in the workspace is a member.".into(),
        ));
    }
    if access == SpaceAccess::Public
        && matches!(levels.members, Some(SpaceLevel::Comment | SpaceLevel::None))
    {
        return Err(Error::Validation(
            "The members of a public space get full, edit or view, as Manage Space offers.".into(),
        ));
    }
    if levels.members == Some(SpaceLevel::None) {
        return Err(Error::Validation(
            "The members of a space get at least view. To keep people out, make the space custom and use --others none.".into(),
        ));
    }
    let full = [levels.members, levels.others].contains(&Some(SpaceLevel::Full));
    if full && !yes {
        return Err(Error::Validation(
            "Full access lets them manage the space, its members and its access. Add --yes to give it.".into(),
        ));
    }
    Ok(())
}

pub fn permission_with_access(
    permission: &Value,
    access: SpaceAccess,
    levels: SpaceLevels,
) -> Result<Value> {
    let mut permission = permission.clone();
    let Some(fields) = permission.as_object_mut() else {
        return Err(Error::Other(
            "The server sent no access settings for this space.".into(),
        ));
    };
    let was_custom = fields.get("visibility").and_then(Value::as_str) == Some("custom");
    if access == SpaceAccess::Custom && !was_custom {
        fields.insert(
            "everyone_else_access_level".into(),
            json!(EVERYONE_ELSE_IN_A_NEW_CUSTOM_SPACE),
        );
    }
    fields.insert("visibility".into(), json!(access.word()));
    if let Some(level) = levels.members {
        fields.insert("member_default_access_level".into(), level.value());
    }
    if let Some(level) = levels.others {
        fields.insert("everyone_else_access_level".into(), level.value());
    }
    Ok(permission)
}

pub fn access_text(permission: &Value) -> String {
    let visibility = str_field(permission, "visibility", "?");
    let members = level_text(
        permission
            .get("member_default_access_level")
            .unwrap_or(&Value::Null),
    );
    match visibility {
        "custom" => format!(
            "custom, members {members}, everyone else {}",
            level_text(
                permission
                    .get("everyone_else_access_level")
                    .unwrap_or(&Value::Null)
            )
        ),
        "public" => format!("public, members {members}"),
        other => other.to_string(),
    }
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
    levels: SpaceLevels,
    yes: bool,
) -> Result<()> {
    check_levels(access, levels, yes)?;
    let body = new_space_body(name, icon, color, access, levels)?;
    let ws = ctx.workspace_id().await?;
    if let Some(icon) = icon {
        check_icon_is_listed(ctx, icon).await?;
    }
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/spaces"),
            Some(body.clone()),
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
        &json!({"view_id": id, "name": name, "access": access.word(), "permission": body["permission"]}),
        id,
    );
    Ok(())
}

pub async fn space_rename(ctx: &Ctx, path: &str, new_name: &str) -> Result<()> {
    need_a_name(new_name)?;
    let (ws, node) = find_space(ctx, path).await?;
    let id = str_field(&node, "view_id", "").to_string();
    ctx.send(
        Method::PATCH,
        &format!("/api/workspace/{ws}/spaces/{id}"),
        Some(json!({"name": new_name})),
    )
    .await?;
    print_space(
        ctx,
        &json!({"view_id": id, "name": new_name}),
        &format!("renamed space {id} to '{new_name}'"),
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

pub async fn space_access(
    ctx: &Ctx,
    path: &str,
    access: SpaceAccess,
    levels: SpaceLevels,
    yes: bool,
) -> Result<()> {
    check_levels(access, levels, yes)?;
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
    let permission = permission_with_access(
        current.get("permission").unwrap_or(&Value::Null),
        access,
        levels,
    )?;
    ctx.send(
        Method::PATCH,
        &format!("/api/workspace/{ws}/spaces/{id}"),
        Some(json!({"permission": permission})),
    )
    .await?;
    print_space(
        ctx,
        &json!({"view_id": id, "access": access.word(), "permission": permission}),
        &format!("space {name} ({id}): {}", access_text(&permission)),
    );
    Ok(())
}

pub async fn space_look(ctx: &Ctx, path: &str, look: SpaceLook<'_>) -> Result<()> {
    let body = space_change(&look)?;
    let (ws, node) = find_space(ctx, path).await?;
    let id = str_field(&node, "view_id", "").to_string();
    if let SpaceLook::Icon(name, _) = &look {
        check_icon_is_listed(ctx, name).await?;
    }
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
            SpaceLevels::default(),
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
        let plain = new_space_body(
            "Team",
            None,
            None,
            SpaceAccess::Public,
            SpaceLevels::default(),
        )
        .unwrap();
        assert_eq!(plain["space_icon"], "");
        assert_eq!(plain["space_icon_color"], "");
        assert_eq!(plain["permission"]["visibility"], "public");
        let icon = new_space_body(
            "Team",
            Some("map_travel/airplane"),
            None,
            SpaceAccess::Public,
            SpaceLevels::default(),
        )
        .unwrap();
        assert_eq!(icon["space_icon_color"], "0xFFA34AFD");
    }

    #[test]
    fn a_space_needs_a_name_and_a_well_formed_icon() {
        assert!(
            new_space_body(" ", None, None, SpaceAccess::Public, SpaceLevels::default()).is_err()
        );
        assert!(new_space_body(
            "Team",
            Some("airplane"),
            None,
            SpaceAccess::Public,
            SpaceLevels::default()
        )
        .is_err());
    }

    #[test]
    fn a_change_of_access_keeps_the_other_settings_of_the_space() {
        let current = json!({"visibility": "public", "invite_policy": "members_and_owners",
            "security": {"disable_export": true}});
        let changed =
            permission_with_access(&current, SpaceAccess::Private, SpaceLevels::default()).unwrap();
        assert_eq!(
            changed,
            json!({"visibility": "private", "invite_policy": "members_and_owners",
                "security": {"disable_export": true}})
        );
        assert!(
            permission_with_access(&Value::Null, SpaceAccess::Public, SpaceLevels::default())
                .is_err()
        );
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

    fn web_permission(visibility: &str, members: i64, others: Value) -> Value {
        json!({"visibility": visibility, "owner_access_level": 50,
            "member_default_access_level": members, "everyone_else_access_level": others,
            "invite_policy": "owners_only", "sidebar_edit_policy": "owners_only",
            "invite_link_enabled": false,
            "security": {"disable_guests": false, "disable_public_links": false, "disable_export": false}})
    }

    #[test]
    fn a_new_custom_space_is_sent_as_the_create_space_window_sends_it() {
        let body = new_space_body(
            "Team",
            None,
            None,
            SpaceAccess::Custom,
            SpaceLevels::default(),
        )
        .unwrap();
        assert_eq!(body["permission"], web_permission("custom", 30, json!(10)));
    }

    #[test]
    fn a_public_space_made_custom_lets_everyone_else_view_as_the_web_app_does() {
        let public = web_permission("public", 30, Value::Null);
        let custom =
            permission_with_access(&public, SpaceAccess::Custom, SpaceLevels::default()).unwrap();
        assert_eq!(custom, web_permission("custom", 30, json!(10)));
        let closed = web_permission("custom", 30, Value::Null);
        let kept =
            permission_with_access(&closed, SpaceAccess::Custom, SpaceLevels::default()).unwrap();
        assert_eq!(kept, closed);
    }

    #[test]
    fn the_levels_are_the_values_of_the_web_app_menus() {
        let public = web_permission("public", 30, Value::Null);
        let levels = SpaceLevels {
            members: Some(SpaceLevel::Comment),
            others: Some(SpaceLevel::None),
        };
        let custom = permission_with_access(&public, SpaceAccess::Custom, levels).unwrap();
        assert_eq!(custom, web_permission("custom", 20, Value::Null));
        let members_view = SpaceLevels {
            members: Some(SpaceLevel::View),
            others: None,
        };
        let back = permission_with_access(&custom, SpaceAccess::Public, members_view).unwrap();
        assert_eq!(back, web_permission("public", 10, Value::Null));
        assert_eq!(
            access_text(&custom),
            "custom, members can view and comment, everyone else no access"
        );
        assert_eq!(access_text(&back), "public, members can view");
    }

    #[test]
    fn levels_that_the_web_app_does_not_offer_are_refused_and_full_access_needs_a_yes() {
        let levels = |members, others| SpaceLevels { members, others };
        let custom = SpaceAccess::Custom;
        assert!(check_levels(
            custom,
            levels(Some(SpaceLevel::Edit), Some(SpaceLevel::None)),
            false
        )
        .is_ok());
        assert!(check_levels(custom, levels(None, Some(SpaceLevel::Full)), false).is_err());
        assert!(check_levels(custom, levels(None, Some(SpaceLevel::Full)), true).is_ok());
        assert!(check_levels(custom, levels(Some(SpaceLevel::None), None), true).is_err());
        let public = SpaceAccess::Public;
        assert!(check_levels(public, levels(None, Some(SpaceLevel::View)), false).is_err());
        assert!(check_levels(public, levels(Some(SpaceLevel::Comment), None), false).is_err());
        assert!(check_levels(public, levels(Some(SpaceLevel::View), None), false).is_ok());
        assert!(check_levels(
            SpaceAccess::Private,
            levels(Some(SpaceLevel::View), None),
            false
        )
        .is_err());
    }
}
