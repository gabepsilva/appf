//! page create / info / rename / move / trash / restore / delete / duplicate, trash list.

use appf_core::output::{print_json, print_table, str_field};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

use crate::tree::layout_word;
use crate::Layout;

fn not_workspace(ws: &str, id: &str, what: &str) -> Result<()> {
    if id == ws {
        return Err(Error::Validation(format!(
            "{what} must be a space or a page, not the workspace root. \
             Pick a space with `appf space list`."
        )));
    }
    Ok(())
}

fn print_done(ctx: &Ctx, value: &Value, line: String) {
    if ctx.json {
        print_json(value);
    } else {
        println!("{line}");
    }
}

/// Create a page; prints the new view id (and database id when there is one).
pub async fn page_create(ctx: &Ctx, parent: &str, name: &str, layout: Layout) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let parent_id = ctx.resolve_view_id(&ws, parent).await?;
    not_workspace(&ws, &parent_id, "The parent")?;
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view"),
            Some(json!({
                "parent_view_id": parent_id,
                "name": name,
                "layout": layout.number(),
            })),
        )
        .await?;
    if ctx.json {
        print_json(&data);
        return Ok(());
    }
    println!("{}", str_field(&data, "view_id", "(no view id returned)"));
    if let Some(db) = data.get("database_id").and_then(Value::as_str) {
        println!("database {db}");
    }
    Ok(())
}

/// Show the details of a page.
pub async fn page_info(ctx: &Ctx, path: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let data = ctx
        .get(&format!("/api/workspace/{ws}/page-view/{id}"), &[])
        .await?;
    // The answer also carries the whole document; keep only the view.
    let view = data.get("view").cloned().unwrap_or(data);
    if ctx.json {
        print_json(&view);
        return Ok(());
    }
    let flag = |key: &str| match view.get(key).and_then(Value::as_bool) {
        Some(true) => "yes",
        _ => "no",
    };
    let kids = view
        .get("children")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    println!("name:        {}", str_field(&view, "name", ""));
    println!("view id:     {}", str_field(&view, "view_id", "?"));
    println!("type:        {}", layout_word(&view));
    println!("parent:      {}", str_field(&view, "parent_view_id", "-"));
    println!("created:     {}", str_field(&view, "created_at", "-"));
    println!("last edited: {}", str_field(&view, "last_edited_time", "-"));
    println!("children:    {kids}");
    println!("private:     {}", flag("is_private"));
    println!("favorite:    {}", flag("is_favorite"));
    println!("locked:      {}", flag("is_locked"));
    println!("published:   {}", flag("is_published"));
    Ok(())
}

/// Change the name of a page.
pub async fn page_rename(ctx: &Ctx, path: &str, new_name: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let data = ctx
        .send(
            Method::PATCH,
            &format!("/api/workspace/{ws}/page-view/{id}"),
            Some(json!({"name": new_name})),
        )
        .await?;
    print_done(
        ctx,
        &json!({"view_id": id, "name": new_name, "response": data}),
        format!("renamed {id} to '{new_name}'"),
    );
    Ok(())
}

/// Move a page under a new parent, after a sibling or first.
pub async fn page_move(
    ctx: &Ctx,
    path: &str,
    new_parent: &str,
    after: Option<&str>,
) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let parent_id = ctx.resolve_view_id(&ws, new_parent).await?;
    not_workspace(&ws, &parent_id, "The new parent")?;
    let prev = match after {
        Some(a) => Some(ctx.resolve_view_id(&ws, a).await?),
        None => None,
    };
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{id}/move"),
            Some(json!({"new_parent_view_id": parent_id, "prev_view_id": prev})),
        )
        .await?;
    print_done(
        ctx,
        &json!({"view_id": id, "new_parent_view_id": parent_id, "prev_view_id": prev, "response": data}),
        format!("moved {id} under {parent_id}"),
    );
    Ok(())
}

/// Move a page to the trash.
pub async fn page_trash(ctx: &Ctx, path: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    not_workspace(&ws, &id, "The page")?;
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{id}/move-to-trash"),
            None,
        )
        .await?;
    print_done(
        ctx,
        &json!({"view_id": id, "status": "trashed", "response": data}),
        format!("moved {id} to the trash"),
    );
    Ok(())
}

/// Take a page out of the trash.
pub async fn page_restore(ctx: &Ctx, view_id: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, view_id).await?;
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{id}/restore-from-trash"),
            None,
        )
        .await?;
    print_done(
        ctx,
        &json!({"view_id": id, "status": "restored", "response": data}),
        format!("restored {id}"),
    );
    Ok(())
}

fn trash_views(data: &Value) -> Vec<Value> {
    data.get("views")
        .and_then(Value::as_array)
        .or_else(|| data.as_array())
        .cloned()
        .unwrap_or_default()
}

/// Delete one page for good. It must already be in the trash.
pub async fn page_delete(ctx: &Ctx, view_id: &str, yes: bool) -> Result<()> {
    if !yes {
        return Err(Error::Validation(
            "This deletes the page for good. Run it again with --yes to confirm.".into(),
        ));
    }
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, view_id).await?;
    let trash = ctx
        .get(&format!("/api/workspace/{ws}/trash"), &[])
        .await?;
    if !trash_views(&trash)
        .iter()
        .any(|v| str_field(v, "view_id", "") == id)
    {
        return Err(Error::Validation(format!(
            "{id} is not in the trash. Run `appf page trash {id}` first."
        )));
    }
    let data = ctx
        .send(Method::DELETE, &format!("/api/workspace/{ws}/trash/{id}"), None)
        .await?;
    print_done(
        ctx,
        &json!({"view_id": id, "status": "deleted", "response": data}),
        format!("deleted {id} for good"),
    );
    Ok(())
}

/// Copy a page next to the original.
pub async fn page_duplicate(ctx: &Ctx, path: &str, suffix: Option<&str>) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{id}/duplicate"),
            Some(json!({"suffix": suffix})),
        )
        .await?;
    print_done(
        ctx,
        &json!({"source": id, "response": data}),
        format!("duplicated {id}"),
    );
    Ok(())
}

/// What is in the trash.
pub async fn trash_list(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let data = ctx
        .get(&format!("/api/workspace/{ws}/trash"), &[])
        .await?;
    if ctx.json {
        print_json(&data);
        return Ok(());
    }
    let views = trash_views(&data);
    if views.is_empty() {
        println!("(trash is empty)");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = views
        .iter()
        .map(|v| {
            vec![
                layout_word(v),
                str_field(v, "view_id", "?").to_string(),
                str_field(v, "deleted_at", "-").to_string(),
                str_field(v, "name", "").to_string(),
            ]
        })
        .collect();
    print_table(&["TYPE", "VIEW ID", "DELETED", "NAME"], &rows);
    Ok(())
}
