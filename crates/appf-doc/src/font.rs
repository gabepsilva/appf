use std::convert::Infallible;
use std::fmt;
use std::str::FromStr;

use appf_core::output::print_json;
use appf_core::{Ctx, Error, Result};
use clap::Args;
use serde_json::{json, Value};
use yrs::{Any, Doc};

use crate::actions::{format_text, say, Coloured, BLOCK_ID_HELP};
use crate::modify::UNCHANGED;
use crate::ops;

const FONT_KEY: &str = "font_family";
const LONGEST_NAME: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Font {
    Default,
    Named(String),
}

impl Font {
    fn stored(&self) -> Option<&str> {
        match self {
            Font::Default => None,
            Font::Named(name) => Some(name),
        }
    }

    fn check(&self) -> Result<()> {
        let Font::Named(name) = self else {
            return Ok(());
        };
        let fits = |ch: char| ch.is_alphanumeric() || matches!(ch, ' ' | '-' | '_' | '.');
        if name.chars().any(char::is_alphanumeric)
            && name.chars().all(fits)
            && name.chars().count() <= LONGEST_NAME
        {
            return Ok(());
        }
        Err(Error::Validation(format!(
            "'{name}' is not the name of a font. Give the name as Google Fonts writes it, such as \"Playfair Display\", or default. {UNCHANGED}"
        )))
    }
}

impl FromStr for Font {
    type Err = Infallible;

    fn from_str(raw: &str) -> std::result::Result<Self, Self::Err> {
        let name = raw.trim();
        Ok(if name.eq_ignore_ascii_case("default") {
            Font::Default
        } else {
            Font::Named(name.to_string())
        })
    }
}

impl fmt::Display for Font {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.stored().unwrap_or("default"))
    }
}

pub fn set_font(doc: &Doc, id: &str, font: &Font, matching: Option<&str>) -> Result<Coloured> {
    font.check()?;
    let value = font.stored().map_or(Any::Null, Any::from);
    format_text(doc, id, vec![(FONT_KEY, value)], matching, "to give a font")
}

#[derive(Debug, Args)]
pub struct FontArgs {
    #[arg(help = crate::PATH_HELP)]
    path: String,
    #[arg(allow_hyphen_values = true, help = BLOCK_ID_HELP)]
    block_id: String,
    #[arg(
        value_name = "FONT",
        help = "Name of the font as Google Fonts writes it, with its capitals, such as \"Playfair Display\". `default` takes the font away. The name is not looked up: the apps show a font they do not know as the default one"
    )]
    font: Font,
    #[arg(
        long = "match",
        value_name = "TEXT",
        allow_hyphen_values = true,
        help = "Only this text, each place it is in the block (exact, with capitals). Default: the whole text of the block"
    )]
    matching: Option<String>,
}

pub async fn font(
    ctx: &Ctx,
    path: &str,
    block_id: &str,
    font: &Font,
    matching: Option<&str>,
) -> Result<Value> {
    font.check()?;
    let open = ops::OpenDoc::to_change(ctx, path).await?;
    let done = set_font(&open.doc, block_id, font, matching)?;
    let bytes = open.push(ctx).await?;
    Ok(json!({
        "view_id": open.id, "block_id": block_id, "type": done.ty,
        "font": font.stored(), "spans": done.spans, "update_bytes": bytes,
    }))
}

pub async fn run(ctx: &Ctx, args: FontArgs) -> Result<()> {
    let matching = args.matching.as_deref();
    let out = font(ctx, &args.path, &args.block_id, &args.font, matching).await?;
    if ctx.json {
        print_json(&out);
        return Ok(());
    }
    let place = match matching {
        None => "the whole text".to_string(),
        Some(_) => format!("{} place(s)", out["spans"]),
    };
    say(format!(
        "Font {} on {place} of {} block {}.",
        args.font,
        out["type"].as_str().unwrap_or_default(),
        args.block_id
    ));
    Ok(())
}
