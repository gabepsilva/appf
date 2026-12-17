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

async fn find_space(ctx: &Ctx, path: &str) -> Result<(String, Value)> {
    let ws = ctx.workspace_id().await?;
    let node = ctx.resolve_path(&ws, Some(path)).await?;
    if layout_word(&node) != "space" {
        return Err(Error::Validation(format!(
            "'{}' is a {}, not a space. Set the icon of a page with `appf page icon`.",
            term_safe_line(path),
            layout_word(&node)
        )));
    }
    Ok((ws, node))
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
