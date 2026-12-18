use appf_core::ctx::find_view;
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::{Ctx, Error, Method, Result};
use serde_json::{json, Value};

use crate::look::look_lines;
use crate::settings::{width_of, width_text};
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
        println!("{}", term_safe_line(&line));
    }
}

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
    println!(
        "{}",
        term_safe_line(str_field(&data, "view_id", "(no view id returned)"))
    );
    if let Some(db) = data.get("database_id").and_then(Value::as_str) {
        println!("database {}", term_safe_line(db));
    }
    Ok(())
}

pub async fn page_info_value(ctx: &Ctx, path: &str) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let page_path = format!("/api/workspace/{ws}/page-view/{id}");
    let (data, tree) = tokio::join!(ctx.get(&page_path, &[]), ctx.folder_tree(&ws));
    let data = data?;
    let mut view = data.get("view").cloned().unwrap_or(data);
    let in_folder = tree
        .ok()
        .and_then(|tree| find_view(&tree, &id).and_then(|node| node.get("children").cloned()));
    if let (Some(children), Some(map)) = (in_folder, view.as_object_mut()) {
        map.insert("children".into(), children);
    }
    Ok(view)
}

pub fn info_lines(view: &Value) -> Vec<String> {
    let flag = |key: &str| match view.get(key).and_then(Value::as_bool) {
        Some(true) => "yes",
        _ => "no",
    };
    let kids = view
        .get("children")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let has_uncounted_children =
        kids == 0 && view.get("has_children").and_then(Value::as_bool) == Some(true);
    let children = if has_uncounted_children {
        "some, too deep in the folder to count".to_string()
    } else {
        kids.to_string()
    };
    let field = |key: &str, default: &str| term_safe_line(str_field(view, key, default));
    let mut lines = vec![
        format!("name:        {}", field("name", "")),
        format!("view id:     {}", field("view_id", "?")),
        format!("type:        {}", layout_word(view)),
        format!("parent:      {}", field("parent_view_id", "-")),
        format!("created:     {}", field("created_at", "-")),
        format!("last edited: {}", field("last_edited_time", "-")),
        format!("children:    {children}"),
    ];
    lines.extend(look_lines(view));
    if layout_word(view) == "page" {
        let width = width_of(view.get("extra").unwrap_or(&Value::Null));
        lines.push(format!("width:       {}", width_text(width)));
    }
    lines.extend([
        format!("private:     {}", flag("is_private")),
        format!("favorite:    {}", flag("is_favorite")),
        format!("locked:      {}", flag("is_locked")),
        format!("published:   {}", flag("is_published")),
    ]);
    lines
}

pub async fn page_info(ctx: &Ctx, path: &str) -> Result<()> {
    let view = page_info_value(ctx, path).await?;
    if ctx.json {
        print_json(&view);
        return Ok(());
    }
    for line in info_lines(&view) {
        println!("{line}");
    }
    Ok(())
}

pub async fn page_rename(ctx: &Ctx, path: &str, new_name: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let data = ctx
        .send(
            Method::POST,
            &format!("/api/workspace/{ws}/page-view/{id}/update-name"),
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

pub async fn page_move(ctx: &Ctx, path: &str, new_parent: &str, after: Option<&str>) -> Result<()> {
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

pub async fn page_restore_all(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let trash = ctx.get(&format!("/api/workspace/{ws}/trash"), &[]).await?;
    let restored: Vec<Value> = trash_views(&trash)
        .iter()
        .map(|v| json!({"view_id": str_field(v, "view_id", ""), "name": str_field(v, "name", "")}))
        .collect();
    if !restored.is_empty() {
        ctx.send(
            Method::POST,
            &format!("/api/workspace/{ws}/restore-all-pages-from-trash"),
            None,
        )
        .await?;
    }
    if ctx.json {
        print_json(&json!({"restored": restored}));
        return Ok(());
    }
    if restored.is_empty() {
        println!("The trash is empty; nothing was restored.");
        return Ok(());
    }
    for view in &restored {
        println!(
            "restored {}  {}",
            term_safe_line(str_field(view, "view_id", "")),
            term_safe_line(str_field(view, "name", ""))
        );
    }
    Ok(())
}

fn trash_views(data: &Value) -> &[Value] {
    data.get("views")
        .and_then(Value::as_array)
        .or_else(|| data.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub async fn page_delete(ctx: &Ctx, view_id: &str, yes: bool) -> Result<()> {
    if !yes {
        return Err(Error::Validation(
            "This deletes the page for good. Run it again with --yes to confirm.".into(),
        ));
    }
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, view_id).await?;
    let trash = ctx.get(&format!("/api/workspace/{ws}/trash"), &[]).await?;
    if !trash_views(&trash)
        .iter()
        .any(|v| str_field(v, "view_id", "") == id)
    {
        return Err(Error::Validation(format!(
            "{id} is not in the trash. Run `appf page trash {id}` first."
        )));
    }
    let data = ctx
        .send(
            Method::DELETE,
            &format!("/api/workspace/{ws}/trash/{id}"),
            None,
        )
        .await?;
    print_done(
        ctx,
        &json!({"view_id": id, "status": "deleted", "response": data}),
        format!("deleted {id} for good"),
    );
    Ok(())
}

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

pub async fn trash_list(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let data = ctx.get(&format!("/api/workspace/{ws}/trash"), &[]).await?;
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
