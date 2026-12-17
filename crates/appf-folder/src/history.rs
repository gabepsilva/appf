use std::collections::HashMap;
use std::io::IsTerminal;

use appf_core::collab::decode_document;
use appf_core::collab_doc::COLLAB_TYPE_DOCUMENT;
use appf_core::ctx::{is_uuid, view_names};
use appf_core::output::{print_json, print_table, str_field, term_safe, term_safe_line};
use appf_core::render::{document_to_markdown_with_names, names_other_views};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

use crate::settings::{document_page, DocumentPage};

const WHAT: &str = "Version history";

pub fn shown_versions(versions: &Value) -> Vec<Value> {
    versions
        .as_array()
        .into_iter()
        .flatten()
        .filter(|version| {
            version.get("is_deleted").and_then(Value::as_bool) != Some(true)
                && version.get("deleted_at").is_none_or(Value::is_null)
        })
        .cloned()
        .collect()
}

pub fn version_rows(versions: &[Value]) -> Vec<Vec<String>> {
    versions
        .iter()
        .map(|version| {
            vec![
                str_field(version, "version", "?").to_string(),
                str_field(version, "created_at", "-").to_string(),
                str_field(version, "name", "-").to_string(),
            ]
        })
        .collect()
}

fn check_version_id(version: &str) -> Result<()> {
    if is_uuid(version) {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "'{}' is not a version id. `appf page history <PAGE>` lists the ids.",
        term_safe_line(version)
    )))
}

async fn versions_of(ctx: &Ctx, page: &DocumentPage) -> Result<Vec<Value>> {
    let all = ctx
        .get(
            &format!("/api/workspace/{}/collab/{}/history", page.ws, page.id),
            &[],
        )
        .await?;
    Ok(shown_versions(&all))
}

async fn known_version(ctx: &Ctx, page: &DocumentPage, version: &str) -> Result<Value> {
    check_version_id(version)?;
    versions_of(ctx, page)
        .await?
        .into_iter()
        .find(|known| str_field(known, "version", "").eq_ignore_ascii_case(version))
        .ok_or_else(|| {
            Error::Validation(format!(
                "Page {} has no version {version}. `appf page history {}` lists its versions.",
                page.id, page.id
            ))
        })
}

pub async fn page_history(ctx: &Ctx, path: &str, show: Option<&str>) -> Result<()> {
    let page = document_page(ctx, path, WHAT).await?;
    if let Some(version) = show {
        return show_version(ctx, &page, version).await;
    }
    let versions = versions_of(ctx, &page).await?;
    if ctx.json {
        print_json(&Value::Array(versions));
        return Ok(());
    }
    if versions.is_empty() {
        println!("(no versions of {} yet)", page.id);
        return Ok(());
    }
    print_table(&["VERSION", "CREATED", "NAME"], &version_rows(&versions));
    Ok(())
}

async fn show_version(ctx: &Ctx, page: &DocumentPage, version: &str) -> Result<()> {
    let known = known_version(ctx, page, version).await?;
    let version = str_field(&known, "version", version);
    let answer = ctx
        .client
        .request_bytes_ext(
            Method::GET,
            &format!(
                "/api/workspace/{}/collab/{}/history/{version}",
                page.ws, page.id
            ),
            Some(&[("collab_type", COLLAB_TYPE_DOCUMENT.to_string())]),
            None,
            &[],
        )
        .await?;
    let document = decode_document(&answer.body)?;
    let names = if names_other_views(&document) {
        view_names(&*ctx.folder_tree(&page.ws).await?)
    } else {
        HashMap::new()
    };
    let title = Some(page.name()).filter(|name| !name.is_empty());
    let markdown = document_to_markdown_with_names(&document, title, &names);
    if ctx.json {
        print_json(&json!({
            "view_id": page.id, "version": version, "name": known.get("name"),
            "created_at": known.get("created_at"), "markdown": markdown,
        }));
    } else if std::io::stdout().is_terminal() {
        print!("{}", term_safe(&markdown));
    } else {
        print!("{markdown}");
    }
    Ok(())
}

pub async fn page_restore_version(ctx: &Ctx, path: &str, version: &str) -> Result<()> {
    let page = document_page(ctx, path, WHAT).await?;
    let known = known_version(ctx, &page, version).await?;
    let version = str_field(&known, "version", version);
    let id = &page.id;
    ctx.send(
        Method::POST,
        &format!("/api/workspace/{}/collab/{id}/revert", page.ws),
        Some(json!({"version": version, "collab_type": COLLAB_TYPE_DOCUMENT})),
    )
    .await?;
    if ctx.json {
        print_json(&json!({"view_id": id, "restored_version": version}));
    } else {
        println!(
            "{}",
            term_safe_line(&format!(
                "restored {id} to version {version}; the text it had is kept as a new version"
            ))
        );
    }
    Ok(())
}
