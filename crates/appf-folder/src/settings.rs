use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Map, Value};

use crate::tree::layout_word;

pub const NARROWEST_WIDTH: u32 = 480;
pub const WIDEST_WIDTH: u32 = 1920;
const WIDTH_KEY: &str = "document_width";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    Default,
    Full,
    Fixed(u32),
}

pub fn parse_width(text: &str) -> std::result::Result<Width, String> {
    let wanted = text.trim().to_ascii_lowercase();
    match wanted.as_str() {
        "default" => return Ok(Width::Default),
        "full" => return Ok(Width::Full),
        _ => {}
    }
    let pixels = wanted.strip_suffix("px").unwrap_or(&wanted).trim();
    match pixels.parse::<u32>() {
        Ok(n) if (NARROWEST_WIDTH..=WIDEST_WIDTH).contains(&n) => Ok(Width::Fixed(n)),
        _ => Err(format!(
            "give default, full, or a width in pixels from {NARROWEST_WIDTH} to {WIDEST_WIDTH}, as the web app's Custom width takes"
        )),
    }
}

pub fn width_value(width: Width) -> Option<Value> {
    match width {
        Width::Default => None,
        Width::Full => Some(json!({"mode": "full"})),
        Width::Fixed(pixels) => Some(json!({"mode": "fixed", "max_width": pixels})),
    }
}

pub fn width_of(extra: &Value) -> Width {
    let Some(width) = extra_map(extra).remove(WIDTH_KEY) else {
        return Width::Default;
    };
    match width.get("mode").and_then(Value::as_str) {
        Some("full") => Width::Full,
        Some("fixed") => width
            .get("max_width")
            .and_then(Value::as_f64)
            .filter(|n| n.fract() == 0.0)
            .and_then(|n| u32::try_from(n as i64).ok())
            .filter(|n| (NARROWEST_WIDTH..=WIDEST_WIDTH).contains(n))
            .map_or(Width::Default, Width::Fixed),
        _ => Width::Default,
    }
}

pub fn width_text(width: Width) -> String {
    match width {
        Width::Default => "default".into(),
        Width::Full => "full".into(),
        Width::Fixed(pixels) => format!("{pixels} px"),
    }
}

pub fn extra_map(extra: &Value) -> Map<String, Value> {
    match extra {
        Value::Object(map) => map.clone(),
        Value::String(text) => serde_json::from_str::<Map<String, Value>>(text).unwrap_or_default(),
        _ => Map::new(),
    }
}

pub fn extra_with(extra: &Value, key: &str, value: Option<Value>) -> Value {
    let mut map = extra_map(extra);
    match value {
        Some(value) => map.insert(key.into(), value),
        None => map.remove(key),
    };
    Value::Object(map)
}

pub fn lock_body(view: &Value, locked: bool) -> Value {
    let mut body = json!({"name": str_field(view, "name", ""), "is_locked": locked});
    let icon = view.get("icon").filter(|icon| {
        icon.get("value")
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    });
    if let Some(icon) = icon {
        body["icon"] = icon.clone();
    }
    body
}

pub(crate) struct DocumentPage {
    pub ws: String,
    pub id: String,
    pub view: Value,
}

impl DocumentPage {
    pub fn name(&self) -> &str {
        str_field(&self.view, "name", "")
    }

    pub fn is_locked(&self) -> bool {
        self.view.get("is_locked").and_then(Value::as_bool) == Some(true)
    }
}

pub(crate) async fn document_page(ctx: &Ctx, path: &str, what: &str) -> Result<DocumentPage> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    if id == ws {
        return Err(Error::Validation(format!(
            "The workspace root has no {what}. Name a page."
        )));
    }
    let view = ctx
        .get(
            &format!("/api/workspace/{ws}/view/{id}"),
            &[("depth", "0".to_string())],
        )
        .await?;
    let kind = layout_word(&view);
    if kind != "page" {
        return Err(Error::Validation(format!(
            "{id} is a {kind}. The web app has {what} only for document pages."
        )));
    }
    Ok(DocumentPage { ws, id, view })
}

fn print_done(ctx: &Ctx, value: &Value, line: String) {
    if ctx.json {
        print_json(value);
    } else {
        println!("{}", term_safe_line(&line));
    }
}

pub async fn page_lock(ctx: &Ctx, path: &str, locked: bool) -> Result<()> {
    let page = document_page(ctx, path, "Lock page").await?;
    let id = &page.id;
    ctx.send(
        Method::PATCH,
        &format!("/api/workspace/{}/page-view/{id}", page.ws),
        Some(lock_body(&page.view, locked)),
    )
    .await?;
    let line = if locked {
        format!("locked {id}: its text cannot be changed until it is unlocked")
    } else {
        format!("unlocked {id}")
    };
    print_done(ctx, &json!({"view_id": id, "is_locked": locked}), line);
    Ok(())
}

pub async fn page_width(ctx: &Ctx, path: &str, width: Width) -> Result<()> {
    let page = document_page(ctx, path, "Document width").await?;
    let id = &page.id;
    if page.is_locked() {
        return Err(Error::Validation(format!(
            "Page {id} is locked, and the web app does not change the width of a locked page. \
             Unlock it with `appf page unlock {id}` first."
        )));
    }
    let extra = extra_with(
        page.view.get("extra").unwrap_or(&Value::Null),
        WIDTH_KEY,
        width_value(width),
    );
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{}/page-view/{id}/update-extra", page.ws),
        Some(json!({"extra": extra.to_string()})),
    )
    .await?;
    print_done(
        ctx,
        &json!({"view_id": id, "document_width": width_value(width)}),
        format!("set the width of {id}: {}", width_text(width)),
    );
    Ok(())
}
