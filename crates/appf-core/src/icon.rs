use serde_json::Value;

use crate::output::term_safe_line;
use crate::{Ctx, Error, Method, Result};

pub const ICON_LIST: &str = "/af_icons/icons.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum IconColor {
    Purple,
    Rose,
    Cyan,
    Yellow,
    Pink,
    Green,
    Lime,
    Indigo,
    Gray,
    Red,
    Blue,
    Orange,
}

impl IconColor {
    pub fn code(self) -> &'static str {
        match self {
            IconColor::Purple => "0xFFA34AFD",
            IconColor::Rose => "0xFFFB006D",
            IconColor::Cyan => "0xFF00C8FF",
            IconColor::Yellow => "0xFFFFBA00",
            IconColor::Pink => "0xFFF254BC",
            IconColor::Green => "0xFF2AC985",
            IconColor::Lime => "0xFFAAD93D",
            IconColor::Indigo => "0xFF535CE4",
            IconColor::Gray => "0xFF808080",
            IconColor::Red => "0xFFD2515F",
            IconColor::Blue => "0xFF409BF8",
            IconColor::Orange => "0xFFFF8933",
        }
    }

    pub const ALL: [IconColor; 12] = [
        IconColor::Purple,
        IconColor::Rose,
        IconColor::Cyan,
        IconColor::Yellow,
        IconColor::Pink,
        IconColor::Green,
        IconColor::Lime,
        IconColor::Indigo,
        IconColor::Gray,
        IconColor::Red,
        IconColor::Blue,
        IconColor::Orange,
    ];

    pub fn name(self) -> &'static str {
        match self {
            IconColor::Purple => "purple",
            IconColor::Rose => "rose",
            IconColor::Cyan => "cyan",
            IconColor::Yellow => "yellow",
            IconColor::Pink => "pink",
            IconColor::Green => "green",
            IconColor::Lime => "lime",
            IconColor::Indigo => "indigo",
            IconColor::Gray => "gray",
            IconColor::Red => "red",
            IconColor::Blue => "blue",
            IconColor::Orange => "orange",
        }
    }

    pub fn named_by_code(code: &str) -> Option<IconColor> {
        IconColor::ALL
            .into_iter()
            .find(|color| color.code().eq_ignore_ascii_case(code))
    }
}

pub fn icon_parts(name: &str) -> Result<(&str, &str)> {
    let is_part = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
    };
    match name.split_once('/') {
        Some((group, icon)) if is_part(group) && is_part(icon) => Ok((group, icon)),
        _ => Err(Error::Validation(format!(
            "'{}' is not an icon name. Give GROUP/NAME as the web app's Icon tab has it, \
             such as artificial_intelligence/ai-chip-spark.",
            term_safe_line(name)
        ))),
    }
}

pub async fn served_icons(ctx: &Ctx) -> Result<Value> {
    let answer = ctx
        .client
        .request_bytes_ext(Method::GET, ICON_LIST, None, None, &[])
        .await?;
    Ok(serde_json::from_slice(&answer.body).unwrap_or(Value::Null))
}

fn listed_ids(icons: &Value) -> impl Iterator<Item = &str> {
    icons
        .as_object()
        .into_iter()
        .flat_map(|groups| groups.values())
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|icon| icon.get("id").and_then(Value::as_str))
}

fn warn_unchecked(name: &str, reason: &str) {
    eprintln!(
        "warning: {}",
        term_safe_line(&format!(
            "the icon name '{name}' was not checked: {reason}. A name the web app does not have shows no icon."
        ))
    );
}

pub async fn check_icon_is_listed(ctx: &Ctx, name: &str) -> Result<()> {
    icon_parts(name)?;
    let icons = match served_icons(ctx).await {
        Ok(icons) => icons,
        Err(err @ Error::NotAuthenticated(_)) => return Err(err),
        Err(err) => {
            warn_unchecked(
                name,
                &format!(
                    "the server does not serve the web app's list of icons at {ICON_LIST} ({err})"
                ),
            );
            return Ok(());
        }
    };
    if listed_ids(&icons).next().is_none() {
        warn_unchecked(name, &format!("{ICON_LIST} holds no list of icons"));
        return Ok(());
    }
    if listed_ids(&icons).any(|id| id == name) {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "The web app has no icon named '{}'. Give GROUP/NAME of an icon of its Icon tab; \
         {ICON_LIST} on the server lists them. Nothing was changed.",
        term_safe_line(name)
    )))
}
