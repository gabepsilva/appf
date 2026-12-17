use std::path::Path;

use appf_core::client::MULTIPART_CHUNK_SIZE_BYTES;
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

const EMOJI: i64 = 0;
const IMAGE: i64 = 1;
const ICON: i64 = 2;
const LONGEST_EMOJI: usize = 32;
const ICON_LIST: &str = "/af_icons/icons.json";
const TINT_PREFIX: &str = "appflowy_them_color_tint";
const GRADIENT_PREFIX: &str = "appflowy_them_color_gradient";
const COVER_COLORS: [&str; 10] = [
    "purple",
    "pink",
    "light-pink",
    "orange",
    "yellow",
    "lime",
    "green",
    "aqua",
    "blue",
    "gray",
];
const COVER_GRADIENTS: usize = 10;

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

    const ALL: [IconColor; 12] = [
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum RandomKind {
    Emoji,
    Icon,
}

pub enum IconChoice<'a> {
    Random(RandomKind),
    Emoji(&'a str),
    Icon(&'a str, IconColor),
    File(&'a Path),
    Url(&'a str),
    Remove,
}

pub enum CoverChoice<'a> {
    Color(&'a str),
    File(&'a Path),
    Url(&'a str),
    Remove,
}

pub fn check_emoji(emoji: &str) -> Result<()> {
    let refused = emoji.is_empty()
        || emoji.chars().count() > LONGEST_EMOJI
        || emoji
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        || emoji.is_ascii();
    if refused {
        return Err(Error::Validation(format!(
            "'{}' is not an emoji. Give one emoji, such as 😀, or use --icon, --file or --url.",
            term_safe_line(emoji)
        )));
    }
    Ok(())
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

const RANDOM_EMOJI: [(u32, u32); 3] = [(0x1F600, 0x1F64F), (0x1F400, 0x1F43E), (0x1F337, 0x1F37C)];

pub fn random_below(count: usize) -> usize {
    (uuid::Uuid::new_v4().as_u128() % count.max(1) as u128) as usize
}

pub fn emoji_at(index: usize) -> String {
    let total: usize = RANDOM_EMOJI
        .iter()
        .map(|(first, last)| (last - first + 1) as usize)
        .sum();
    let mut left = index % total;
    for (first, last) in RANDOM_EMOJI {
        let size = (last - first + 1) as usize;
        if left < size {
            return char::from_u32(first + left as u32).map_or_else(String::new, String::from);
        }
        left -= size;
    }
    String::new()
}

pub fn icon_at(icons: &Value, group_pick: usize, icon_pick: usize) -> Option<String> {
    let groups = icons.as_object()?;
    let listed: Vec<&Value> = groups
        .values()
        .filter(|icons| icons.as_array().is_some_and(|list| !list.is_empty()))
        .collect();
    let group = listed.get(group_pick % listed.len().max(1))?.as_array()?;
    let icon = group.get(icon_pick % group.len())?;
    icon.get("id").and_then(Value::as_str).map(str::to_string)
}

async fn random_icon(ctx: &Ctx, kind: RandomKind) -> Result<Value> {
    if kind == RandomKind::Emoji {
        return Ok(json!({"ty": EMOJI, "value": emoji_at(random_below(usize::MAX))}));
    }
    let answer = ctx
        .client
        .request_bytes_ext(Method::GET, ICON_LIST, None, None, &[])
        .await
        .map_err(|err| {
            Error::Other(format!(
                "The server does not serve the web app's list of icons at {ICON_LIST}: {err}"
            ))
        })?;
    let icons: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
    let id = icon_at(&icons, random_below(usize::MAX), random_below(usize::MAX))
        .ok_or_else(|| Error::Other(format!("The list of icons at {ICON_LIST} holds no icon.")))?;
    let color = IconColor::ALL[random_below(IconColor::ALL.len())];
    icon_value(&id, color)
}

pub fn icon_value(name: &str, color: IconColor) -> Result<Value> {
    let (group, icon) = icon_parts(name)?;
    let inner = json!({"color": color.code(), "groupName": group, "iconName": icon});
    Ok(json!({"ty": ICON, "value": inner.to_string()}))
}

pub fn check_web_address(url: &str) -> Result<()> {
    let lower = url.to_ascii_lowercase();
    let has_host = |rest: &str| !rest.is_empty() && !rest.starts_with('/');
    match lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    {
        Some(rest) if has_host(rest) && !url.chars().any(char::is_whitespace) => Ok(()),
        _ => Err(Error::Validation(format!(
            "'{}' is not a web address. Give one that starts with https:// or http://.",
            term_safe_line(url)
        ))),
    }
}

pub fn icon_text(icon: &Value) -> Option<String> {
    let value = icon.get("value").and_then(Value::as_str).unwrap_or("");
    if value.is_empty() {
        return None;
    }
    match icon.get("ty").and_then(Value::as_i64) {
        Some(EMOJI) => Some(format!("emoji {value}")),
        Some(IMAGE) => Some(format!("image {value}")),
        Some(ICON) => {
            let inner: Value = serde_json::from_str(value).unwrap_or(Value::Null);
            let group = str_field(&inner, "groupName", "?");
            let name = str_field(&inner, "iconName", "?");
            let code = str_field(&inner, "color", "");
            let color =
                IconColor::named_by_code(code).map_or(code.to_string(), |c| c.name().to_string());
            let text = format!("icon {group}/{name} {color}");
            Some(text.trim_end().to_string())
        }
        _ => Some(format!("unknown {value}")),
    }
}

pub fn cover_value(color: &str) -> Result<Value> {
    let wanted = color.trim().to_ascii_lowercase();
    let numbered = |prefix: &str, count: usize| {
        wanted
            .strip_prefix(prefix)
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| (1..=count).contains(n))
    };
    let tint = COVER_COLORS
        .iter()
        .position(|name| *name == wanted)
        .map(|index| index + 1)
        .or_else(|| numbered("tint", COVER_COLORS.len()))
        .or_else(|| numbered(TINT_PREFIX, COVER_COLORS.len()));
    if let Some(n) = tint {
        return Ok(json!({"type": "color", "value": format!("{TINT_PREFIX}{n}"), "offset": 0}));
    }
    let gradient = numbered("gradient", COVER_GRADIENTS)
        .or_else(|| numbered(GRADIENT_PREFIX, COVER_GRADIENTS));
    if let Some(n) = gradient {
        return Ok(
            json!({"type": "gradient", "value": format!("{GRADIENT_PREFIX}{n}"), "offset": 0}),
        );
    }
    Err(Error::Validation(format!(
        "'{}' is not a cover colour. Give one of {}, or gradient1 to gradient{COVER_GRADIENTS}.",
        term_safe_line(color),
        COVER_COLORS.join(", ")
    )))
}

pub fn image_cover(url: &str) -> Value {
    json!({"type": "custom", "value": url, "offset": 0})
}

pub fn cover_text(cover: &Value) -> Option<String> {
    let value = cover.get("value").and_then(Value::as_str).unwrap_or("");
    let kind = cover.get("type").and_then(Value::as_str).unwrap_or("");
    if value.is_empty() || kind.is_empty() || kind == "none" {
        return None;
    }
    let numbered = |prefix: &str| {
        value
            .strip_prefix(prefix)
            .and_then(|n| n.parse::<usize>().ok())
    };
    Some(match kind {
        "color" => match numbered(TINT_PREFIX) {
            Some(n) => match COVER_COLORS.get(n.wrapping_sub(1)) {
                Some(name) => format!("colour {name}"),
                None => format!("colour tint{n}"),
            },
            None => format!("colour {value}"),
        },
        "gradient" => match numbered(GRADIENT_PREFIX) {
            Some(n) => format!("gradient{n}"),
            None => format!("gradient {value}"),
        },
        "custom" | "local" => format!("image {value}"),
        "unsplash" => format!("unsplash {value}"),
        "built_in" => format!("built-in image {value}"),
        other => format!("{other} {value}"),
    })
}

pub fn extra_with_cover(extra: &Value, cover: Option<Value>) -> Value {
    crate::settings::extra_with(extra, "cover", cover)
}

pub fn look_lines(view: &Value) -> Vec<String> {
    let icon = view.get("icon").and_then(icon_text);
    let cover = view
        .get("extra")
        .and_then(|extra| match extra {
            Value::String(text) => serde_json::from_str::<Value>(text).ok(),
            other => Some(other.clone()),
        })
        .and_then(|extra| extra.get("cover").and_then(cover_text));
    vec![
        format!(
            "icon:        {}",
            term_safe_line(icon.as_deref().unwrap_or("-"))
        ),
        format!(
            "cover:       {}",
            term_safe_line(cover.as_deref().unwrap_or("-"))
        ),
    ]
}

pub fn favorites_in_sidebar_order(views: &[Value]) -> Vec<Value> {
    let pinned = |view: &Value| {
        view.get("is_pinned")
            .and_then(Value::as_bool)
            .or_else(|| {
                view.get("extra")
                    .and_then(|extra| extra.get("is_pinned"))
                    .and_then(Value::as_bool)
            })
            .unwrap_or(true)
    };
    let mut sorted = views.to_vec();
    sorted.sort_by(|a, b| {
        pinned(b)
            .cmp(&pinned(a))
            .then_with(|| str_field(b, "favorited_at", "").cmp(str_field(a, "favorited_at", "")))
            .then_with(|| str_field(a, "view_id", "").cmp(str_field(b, "view_id", "")))
    });
    for view in &mut sorted {
        let is_pinned = pinned(view);
        if let Some(map) = view.as_object_mut() {
            map.insert("is_pinned".into(), json!(is_pinned));
        }
    }
    sorted
}

fn is_a_space(node: &Value) -> bool {
    crate::tree::layout_word(node) == "space"
}

fn page_path(ws: &str, id: &str) -> String {
    format!("/api/workspace/{ws}/page-view/{id}")
}

async fn page_id(ctx: &Ctx, path: &str) -> Result<(String, String)> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    if id == ws {
        return Err(Error::Validation(
            "The workspace root has no icon, cover or favorite. Name a page.".into(),
        ));
    }
    Ok((ws, id))
}

pub async fn upload_image(ctx: &Ctx, ws: &str, page: &str, file: &Path) -> Result<String> {
    let content_type = mime_guess::from_path(file)
        .first_raw()
        .unwrap_or("application/octet-stream");
    if !content_type.starts_with("image/") {
        return Err(Error::Validation(format!(
            "'{}' is not an image. Give a .png, .jpg, .gif, .webp or .svg file.",
            file.display()
        )));
    }
    let content = appf_core::local_file::read_regular_file(file).map_err(|refused| {
        Error::Validation(format!(
            "Cannot read the local file '{}': {refused}. Check the path.",
            file.display()
        ))
    })?;
    let answer = if content.len() >= MULTIPART_CHUNK_SIZE_BYTES {
        ctx.client
            .upload_file_multipart(ws, page, &content, content_type)
            .await?
    } else {
        ctx.client
            .upload_file_blob_v1(ws, page, &content, content_type)
            .await?
    };
    match answer.get("url").and_then(Value::as_str) {
        Some(url) if !url.is_empty() => Ok(url.to_string()),
        _ => Err(Error::Other(
            "The upload answer has no file address.".into(),
        )),
    }
}

fn print_done(ctx: &Ctx, value: &Value, line: String) {
    if ctx.json {
        print_json(value);
    } else {
        println!("{}", term_safe_line(&line));
    }
}

pub async fn page_icon(ctx: &Ctx, path: &str, choice: IconChoice<'_>) -> Result<()> {
    let icon = match &choice {
        IconChoice::Random(kind) => Some(random_icon(ctx, *kind).await?),
        IconChoice::Emoji(emoji) => {
            check_emoji(emoji)?;
            Some(json!({"ty": EMOJI, "value": emoji}))
        }
        IconChoice::Icon(name, color) => Some(icon_value(name, *color)?),
        IconChoice::Url(url) => {
            check_web_address(url)?;
            Some(json!({"ty": IMAGE, "value": url}))
        }
        IconChoice::File(_) | IconChoice::Remove => None,
    };
    let (ws, id) = page_id(ctx, path).await?;
    if is_a_space(&ctx.resolve_path(&ws, Some(&id)).await?) {
        return Err(Error::Validation(format!(
            "{id} is a space. Set its icon with `appf space icon`."
        )));
    }
    let icon = match (&choice, icon) {
        (IconChoice::File(file), _) => {
            Some(json!({"ty": IMAGE, "value": upload_image(ctx, &ws, &id, file).await?}))
        }
        (_, icon) => icon,
    };
    let sent = icon
        .clone()
        .unwrap_or_else(|| json!({"ty": EMOJI, "value": ""}));
    ctx.send(
        Method::POST,
        &format!("{}/update-icon", page_path(&ws, &id)),
        Some(json!({ "icon": sent })),
    )
    .await?;
    let line = match icon.as_ref().and_then(icon_text) {
        Some(text) => format!("set the icon of {id}: {text}"),
        None => format!("removed the icon of {id}"),
    };
    print_done(ctx, &json!({"view_id": id, "icon": icon}), line);
    Ok(())
}

pub async fn page_cover(ctx: &Ctx, path: &str, choice: CoverChoice<'_>) -> Result<()> {
    let cover = match &choice {
        CoverChoice::Color(color) => Some(cover_value(color)?),
        CoverChoice::Url(url) => {
            check_web_address(url)?;
            Some(image_cover(url))
        }
        CoverChoice::File(_) | CoverChoice::Remove => None,
    };
    let (ws, id) = page_id(ctx, path).await?;
    let cover = match (&choice, cover) {
        (CoverChoice::File(file), _) => {
            Some(image_cover(&upload_image(ctx, &ws, &id, file).await?))
        }
        (_, cover) => cover,
    };
    let base = page_path(&ws, &id);
    let page = ctx.get(&base, &[]).await?;
    let view = page.get("view").unwrap_or(&page);
    let extra = extra_with_cover(view.get("extra").unwrap_or(&Value::Null), cover.clone());
    ctx.send(
        Method::POST,
        &format!("{base}/update-extra"),
        Some(json!({"extra": extra.to_string()})),
    )
    .await?;
    let line = match cover.as_ref().and_then(cover_text) {
        Some(text) => format!("set the cover of {id}: {text}"),
        None => format!("removed the cover of {id}"),
    };
    print_done(ctx, &json!({"view_id": id, "cover": cover}), line);
    Ok(())
}

pub async fn page_favorite(ctx: &Ctx, path: &str, favorite: bool, pinned: bool) -> Result<()> {
    let (ws, id) = page_id(ctx, path).await?;
    let pinned = favorite && pinned;
    ctx.send(
        Method::POST,
        &format!("{}/favorite", page_path(&ws, &id)),
        Some(json!({"is_favorite": favorite, "is_pinned": pinned})),
    )
    .await?;
    let line = match (favorite, pinned) {
        (true, true) => format!("added {id} to the favorites"),
        (true, false) => format!("added {id} to the favorites, under More"),
        (false, _) => format!("removed {id} from the favorites"),
    };
    print_done(
        ctx,
        &json!({"view_id": id, "is_favorite": favorite, "is_pinned": pinned}),
        line,
    );
    Ok(())
}

pub async fn favorites_list(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let data = ctx
        .get(&format!("/api/workspace/{ws}/favorite"), &[])
        .await?;
    let views = data
        .get("views")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let sorted = favorites_in_sidebar_order(views);
    if ctx.json {
        print_json(&Value::Array(sorted));
        return Ok(());
    }
    if sorted.is_empty() {
        println!("(no favorites)");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = sorted
        .iter()
        .map(|view| {
            let pinned = view.get("is_pinned").and_then(Value::as_bool) == Some(true);
            vec![
                str_field(view, "view_id", "?").to_string(),
                if pinned { "sidebar" } else { "more" }.to_string(),
                str_field(view, "favorited_at", "-").to_string(),
                str_field(view, "name", "").to_string(),
            ]
        })
        .collect();
    print_table(&["VIEW ID", "SHOWN IN", "FAVORITED", "NAME"], &rows);
    Ok(())
}
