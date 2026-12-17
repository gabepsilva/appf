use appf_core::client::path_segment;
use appf_core::output::{print_json, str_field, term_safe_line};
use appf_core::web_link::web_app_origin;
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

use crate::print_done;
use crate::publish::published_info;

pub fn check_namespace(namespace: &str) -> Result<()> {
    if namespace.trim().is_empty() {
        return Err(Error::Validation("the namespace cannot be empty".into()));
    }
    if let Some(bad) = namespace
        .chars()
        .find(|c| c.is_whitespace() || "/?#%&\\".contains(*c))
    {
        return Err(Error::Validation(format!(
            "the namespace cannot hold {bad:?}: it is part of a web address"
        )));
    }
    Ok(())
}

pub fn site_address(base_url: &str, namespace: &str) -> String {
    format!("{}/{namespace}", web_app_origin(base_url))
}

pub fn site_lines(site: &Value) -> Vec<String> {
    let homepage = match site.get("homepage") {
        Some(page) if !page.is_null() => format!(
            "{}  ({})",
            str_field(page, "publish_name", "?"),
            str_field(page, "view_id", "?")
        ),
        _ => "-".to_string(),
    };
    vec![
        format!("namespace:  {}", str_field(site, "namespace", "-")),
        format!("address:    {}", str_field(site, "url", "-")),
        format!("homepage:   {homepage}"),
    ]
}

async fn namespace_of(ctx: &Ctx, ws: &str) -> Result<String> {
    let found = ctx
        .get(
            &format!("/api/workspace/{}/publish-namespace", path_segment(ws)?),
            &[],
        )
        .await?;
    found
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| Error::Other("The server sent no publish namespace.".into()))
}

async fn homepage_of(ctx: &Ctx, ws: &str) -> Result<Value> {
    match ctx
        .get(
            &format!("/api/workspace/{}/publish-default", path_segment(ws)?),
            &[],
        )
        .await
    {
        Ok(page) => Ok(page),
        Err(Error::Api { code: Some(-2), .. }) => Ok(Value::Null),
        Err(err) => Err(err),
    }
}

async fn site_now(ctx: &Ctx, ws: &str) -> Result<Value> {
    let namespace = namespace_of(ctx, ws).await?;
    let base_url = ctx.client.base_url().await;
    let homepage = homepage_of(ctx, ws).await?;
    Ok(json!({
        "namespace": namespace,
        "url": site_address(&base_url, &namespace),
        "homepage": homepage,
    }))
}

pub async fn site_show(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let site = site_now(ctx, &ws).await?;
    if ctx.json {
        print_json(&site);
    } else {
        for line in site_lines(&site) {
            println!("{}", term_safe_line(&line));
        }
    }
    Ok(())
}

pub async fn site_namespace(ctx: &Ctx, namespace: &str) -> Result<()> {
    check_namespace(namespace)?;
    let ws = ctx.workspace_id().await?;
    let old = namespace_of(ctx, &ws).await?;
    if old != namespace {
        ctx.send(
            Method::PUT,
            &format!("/api/workspace/{}/publish-namespace", path_segment(&ws)?),
            Some(json!({"old_namespace": old, "new_namespace": namespace})),
        )
        .await?;
    }
    let site = site_now(ctx, &ws).await?;
    let line = format!(
        "the namespace is {}: {}",
        str_field(&site, "namespace", "?"),
        str_field(&site, "url", "?")
    );
    print_done(ctx, &site, &[line]);
    Ok(())
}

pub async fn site_homepage(ctx: &Ctx, path: Option<&str>) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let address = format!("/api/workspace/{}/publish-default", path_segment(&ws)?);
    let line = match path {
        Some(path) => {
            let id = ctx.resolve_view_id(&ws, path).await?;
            if published_info(ctx, &id).await?.is_none() {
                return Err(Error::Validation(format!(
                    "{id} is not published. Publish it with `appf page publish` first: \
                     only a published page can be the homepage."
                )));
            }
            ctx.send(Method::PUT, &address, Some(json!({"view_id": id})))
                .await?;
            format!("the homepage of the site is {id}")
        }
        None => {
            if !homepage_of(ctx, &ws).await?.is_null() {
                ctx.send(Method::DELETE, &address, None).await?;
            }
            "the site has no homepage".to_string()
        }
    };
    let site = site_now(ctx, &ws).await?;
    print_done(ctx, &site, &[line]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_namespace_is_one_part_of_a_web_address() {
        assert!(check_namespace("my-site_1").is_ok());
        assert!(check_namespace("").is_err());
        assert!(check_namespace("two words").is_err());
        assert!(check_namespace("a/b").is_err());
    }

    #[test]
    fn the_site_shows_its_address_and_homepage() {
        let site = json!({
            "namespace": "docs",
            "url": site_address("https://appflowy.example.com/", "docs"),
            "homepage": {"publish_name": "start", "view_id": "v1"},
        });
        assert_eq!(
            site_lines(&site),
            vec![
                "namespace:  docs",
                "address:    https://appflowy.example.com/docs",
                "homepage:   start  (v1)",
            ]
        );
        let bare = json!({"namespace": "docs", "url": "u", "homepage": null});
        assert_eq!(site_lines(&bare)[2], "homepage:   -");
    }
}
