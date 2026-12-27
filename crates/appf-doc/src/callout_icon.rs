use appf_core::checks::check_emoji;
use appf_core::icon::{check_icon_is_listed, icon_parts, IconColor};
use appf_core::output::{print_json, term_safe_line};
use appf_core::{Ctx, Error, Result};
use clap::{ArgGroup, Args};
use serde_json::{json, Map, Value};
use yrs::Doc;

use crate::actions::{change_data, push_changed, say, DataChange, CALLOUT_TYPES};
use crate::modify::UNCHANGED;
use crate::ops;

const ICON_VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutIcon<'a> {
    Emoji(&'a str),
    Named(&'a str, Option<IconColor>),
    Removed,
}

impl<'a> CalloutIcon<'a> {
    pub fn read(text: &'a str, color: Option<IconColor>) -> Result<Self> {
        if text.contains('/') {
            icon_parts(text)?;
            return Ok(CalloutIcon::Named(text, color));
        }
        check_emoji(text).map_err(|_| {
            Error::Validation(format!(
                "'{}' is not an emoji. The --icon of a callout is one emoji, such as 💡, or GROUP/NAME of the web app's Icon tab, such as interface_essential/text-flow-rows.",
                term_safe_line(text)
            ))
        })?;
        if color.is_some() {
            return Err(Error::Validation(
                "--color goes with an icon of the Icon tab (GROUP/NAME); an emoji has its own colours.".into(),
            ));
        }
        Ok(CalloutIcon::Emoji(text))
    }

    pub async fn check_listed(self, ctx: &Ctx) -> Result<()> {
        match self {
            CalloutIcon::Named(name, _) => check_icon_is_listed(ctx, name).await,
            CalloutIcon::Emoji(_) | CalloutIcon::Removed => Ok(()),
        }
    }

    pub fn data(self) -> Result<Map<String, Value>> {
        let (icon, kind) = match self {
            CalloutIcon::Emoji(emoji) => {
                check_emoji(emoji)?;
                (emoji.to_string(), "emoji")
            }
            CalloutIcon::Named(name, color) => {
                let (group, icon) = icon_parts(name)?;
                let color = color.map_or("", IconColor::code);
                let icon =
                    format!(r#"{{"groupName":"{group}","iconName":"{icon}","color":"{color}"}}"#);
                (icon, "icon")
            }
            CalloutIcon::Removed => (String::new(), "icon"),
        };
        Ok(Map::from_iter([
            ("icon".to_string(), json!(icon)),
            ("icon_type".to_string(), json!(kind)),
            ("version".to_string(), json!(ICON_VERSION)),
        ]))
    }

    fn shown(self) -> String {
        match self {
            CalloutIcon::Emoji(emoji) => emoji.to_string(),
            CalloutIcon::Named(name, None) => name.to_string(),
            CalloutIcon::Named(name, Some(color)) => format!("{name} {}", color.name()),
            CalloutIcon::Removed => "none".to_string(),
        }
    }
}

pub fn set_callout_icon(doc: &Doc, id: &str, icon: CalloutIcon<'_>) -> Result<DataChange> {
    let wanted = icon.data()?;
    change_data(doc, id, &CALLOUT_TYPES, "icon of its own", |_, data| {
        data.extend(wanted);
        Ok(())
    })
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("look").required(true).args(["emoji", "icon", "remove"])))]
pub struct CalloutIconArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(
        allow_hyphen_values = true,
        help = "Block id of the callout, as `appf doc blocks --all` shows it"
    )]
    block_id: String,
    #[arg(help = "One emoji, such as 💡")]
    emoji: Option<String>,
    #[arg(
        long,
        value_name = "GROUP/NAME",
        help = "An icon of the web app's Icon tab, such as interface_essential/text-flow-rows"
    )]
    icon: Option<String>,
    #[arg(
        long,
        value_enum,
        requires = "icon",
        help = "Colour of the --icon, one of the web app's twelve. Without it the icon has the colour that goes with the callout"
    )]
    color: Option<IconColor>,
    #[arg(long, help = "Remove the icon")]
    remove: bool,
}

impl CalloutIconArgs {
    fn choice(&self) -> Result<CalloutIcon<'_>> {
        if self.icon.is_none() && self.color.is_some() {
            return Err(Error::Validation(
                "--color goes with --icon GROUP/NAME. Nothing was changed.".into(),
            ));
        }
        Ok(match (self.emoji.as_deref(), self.icon.as_deref()) {
            (Some(emoji), _) => {
                check_emoji(emoji)?;
                CalloutIcon::Emoji(emoji)
            }
            (None, Some(name)) => {
                icon_parts(name)?;
                CalloutIcon::Named(name, self.color)
            }
            (None, None) => CalloutIcon::Removed,
        })
    }
}

pub async fn callout_icon(
    ctx: &Ctx,
    path: &str,
    block_id: &str,
    icon: CalloutIcon<'_>,
) -> Result<Value> {
    let stored = icon.data()?;
    icon.check_listed(ctx).await?;
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = set_callout_icon(&open.doc, block_id, icon)?;
    let bytes = push_changed(ctx, &open, done.changed).await?;
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": done.ty,
        "icon": stored["icon"], "icon_type": stored["icon_type"],
        "changed": done.changed, "update_bytes": bytes,
    }))
}

pub async fn run(ctx: &Ctx, args: CalloutIconArgs) -> Result<()> {
    let icon = args.choice()?;
    let out = callout_icon(ctx, &args.path, &args.block_id, icon).await?;
    if ctx.json {
        print_json(&out);
    } else if out["changed"] == json!(true) {
        say(format!(
            "Icon of callout block {}: {}.",
            args.block_id,
            icon.shown()
        ));
    } else {
        say(format!(
            "Callout block {} has that icon already. {UNCHANGED}",
            args.block_id
        ));
    }
    Ok(())
}
