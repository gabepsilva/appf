use appf_core::client::path_segment;
use appf_core::output::{print_json, print_table, str_field};
use appf_core::web_link::published_link;
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Map, Value};

use crate::{needs_yes, print_done};

#[derive(Debug, Default, Clone)]
pub struct PublishOptions {
    pub name: Option<String>,
    pub comments: Option<bool>,
    pub duplicate: Option<bool>,
}

pub async fn page_publish(ctx: &Ctx, path: &str, options: PublishOptions) -> Result<()> {
    if let Some(name) = &options.name {
        check_publish_name(name)?;
    }
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let before = published_info(ctx, &id).await?;
    let body = if before.is_some() {
        json!({})
    } else {
        first_publish_body(&options)
    };
    ctx.send(
        Method::POST,
        &format!(
            "/api/workspace/{}/page-view/{}/publish",
            path_segment(&ws)?,
            path_segment(&id)?
        ),
        Some(body),
    )
    .await?;
    if let Some(before) = &before {
        update_published(ctx, &ws, &id, before, &options).await?;
    }
    let info = published_info(ctx, &id)
        .await?
        .ok_or_else(|| Error::Other(format!("The server did not publish {id}.")))?;
    let base_url = ctx.client.base_url().await;
    let value = with_url(&base_url, info);
    let verb = if before.is_some() {
        "published again"
    } else {
        "published"
    };
    let mut lines = vec![format!("{verb} {id}: anyone with the address can read it")];
    lines.extend(publish_lines(&value));
    print_done(ctx, &value, &lines);
    Ok(())
}

fn first_publish_body(options: &PublishOptions) -> Value {
    let mut body = Map::new();
    if let Some(name) = &options.name {
        body.insert("publish_name".into(), json!(name));
    }
    if let Some(on) = options.comments {
        body.insert("comments_enabled".into(), json!(on));
    }
    if let Some(on) = options.duplicate {
        body.insert("duplicate_enabled".into(), json!(on));
    }
    Value::Object(body)
}

async fn update_published(
    ctx: &Ctx,
    ws: &str,
    id: &str,
    before: &Value,
    options: &PublishOptions,
) -> Result<()> {
    let ws = path_segment(ws)?;
    if let Some(name) = options
        .name
        .as_ref()
        .filter(|name| name.as_str() != str_field(before, "publish_name", ""))
    {
        ctx.send(
            Method::PATCH,
            &format!("/api/workspace/{ws}/publish"),
            Some(json!([{"view_id": id, "publish_name": name}])),
        )
        .await?;
    }
    let mut config = Map::new();
    if let Some(on) = options.comments {
        config.insert("comments_enabled".into(), json!(on));
    }
    if let Some(on) = options.duplicate {
        config.insert("duplicate_enabled".into(), json!(on));
    }
    if !config.is_empty() {
        ctx.send(
            Method::PATCH,
            &format!("/api/workspace/{ws}/publish/{}/config", path_segment(id)?),
            Some(Value::Object(config)),
        )
        .await?;
    }
    Ok(())
}

pub fn check_publish_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::Validation("the publish name cannot be empty".into()));
    }
    if let Some(bad) = name
        .chars()
        .find(|c| c.is_whitespace() || "/?#%&\\".contains(*c))
    {
        return Err(Error::Validation(format!(
            "the publish name cannot hold {bad:?}: it is part of a web address"
        )));
    }
    Ok(())
}

pub async fn page_unpublish(ctx: &Ctx, path: &str, yes: bool) -> Result<()> {
    needs_yes(
        yes,
        "This takes the page off the web: its public address stops working.",
    )?;
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    if published_info(ctx, &id).await?.is_none() {
        return Err(Error::Validation(format!("{id} is not published")));
    }
    ctx.send(
        Method::POST,
        &format!(
            "/api/workspace/{}/page-view/{}/unpublish",
            path_segment(&ws)?,
            path_segment(&id)?
        ),
        None,
    )
    .await?;
    print_done(
        ctx,
        &json!({"view_id": id, "status": "unpublished"}),
        &[format!("unpublished {id}")],
    );
    Ok(())
}

pub async fn page_published(ctx: &Ctx, path: Option<&str>) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let base_url = ctx.client.base_url().await;
    if let Some(path) = path {
        let id = ctx.resolve_view_id(&ws, path).await?;
        let info = published_info(ctx, &id).await?;
        let value = info.map_or(Value::Null, |info| with_url(&base_url, info));
        if ctx.json {
            print_json(&value);
        } else if value.is_null() {
            println!("{id} is not published");
        } else {
            for line in publish_lines(&value) {
                println!("{}", appf_core::output::term_safe_line(&line));
            }
        }
        return Ok(());
    }
    let namespace = ctx
        .get(
            &format!("/api/workspace/{}/publish-namespace", path_segment(&ws)?),
            &[],
        )
        .await?;
    let namespace = namespace
        .as_str()
        .ok_or_else(|| Error::Other("The server sent no publish namespace.".into()))?;
    let outline = ctx
        .get(
            &format!(
                "/api/workspace/published-outline/{}",
                path_segment(namespace)?
            ),
            &[],
        )
        .await?;
    let pages: Vec<Value> = published_pages(&outline)
        .into_iter()
        .map(|mut page| {
            page["namespace"] = json!(namespace);
            let name = str_field(&page, "publish_name", "").to_string();
            page["url"] = json!(published_link(&base_url, namespace, &name));
            page
        })
        .collect();
    if ctx.json {
        print_json(&Value::Array(pages));
        return Ok(());
    }
    if pages.is_empty() {
        println!("(no published pages)");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = pages
        .iter()
        .map(|page| {
            vec![
                str_field(page, "view_id", "?").to_string(),
                str_field(page, "publish_timestamp", "-").to_string(),
                str_field(page, "url", "").to_string(),
                str_field(page, "name", "").to_string(),
            ]
        })
        .collect();
    print_table(&["VIEW ID", "PUBLISHED", "ADDRESS", "NAME"], &rows);
    Ok(())
}

pub fn published_pages(outline: &Value) -> Vec<Value> {
    let mut found = Vec::new();
    collect_published(outline, &mut found);
    found.sort_by(|a, b| {
        str_field(b, "publish_timestamp", "").cmp(str_field(a, "publish_timestamp", ""))
    });
    found
}

fn collect_published(node: &Value, found: &mut Vec<Value>) {
    if node.get("is_published").and_then(Value::as_bool) == Some(true) {
        let mut page = node.clone();
        if let Some(map) = page.as_object_mut() {
            map.remove("children");
        }
        found.push(page);
    }
    for child in node
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        collect_published(child, found);
    }
}

pub(crate) async fn published_info(ctx: &Ctx, id: &str) -> Result<Option<Value>> {
    match ctx
        .get(
            &format!("/api/workspace/v1/published-info/{}", path_segment(id)?),
            &[],
        )
        .await
    {
        Ok(info) if info["unpublished_timestamp"].is_null() => Ok(Some(info)),
        Ok(_) => Ok(None),
        Err(Error::Api { code: Some(-2), .. }) => Ok(None),
        Err(err) => Err(err),
    }
}

fn with_url(base_url: &str, mut info: Value) -> Value {
    let namespace = str_field(&info, "namespace", "").to_string();
    let name = str_field(&info, "publish_name", "").to_string();
    if !namespace.is_empty() && !name.is_empty() {
        info["url"] = json!(published_link(base_url, &namespace, &name));
    }
    info
}

pub fn publish_lines(info: &Value) -> Vec<String> {
    let switch = |key: &str| match info.get(key).and_then(Value::as_bool) {
        Some(true) => "on",
        Some(false) => "off",
        None => "-",
    };
    vec![
        format!("address:    {}", str_field(info, "url", "-")),
        format!("name:       {}", str_field(info, "publish_name", "-")),
        format!("comments:   {}", switch("comments_enabled")),
        format!("duplicate:  {}", switch("duplicate_enabled")),
        format!("published:  {}", str_field(info, "publish_timestamp", "-")),
        format!("by:         {}", str_field(info, "publisher_email", "-")),
    ]
}
