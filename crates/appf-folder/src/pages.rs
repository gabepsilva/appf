use std::collections::HashSet;

use appf_core::ctx::{find_view, is_uuid, resolve_in_tree};
use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::view_create::{
    create_default, database_page_request, document_page_request, NewDatabase, NewPage, Place,
};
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

pub async fn create_page(
    ctx: &Ctx,
    parent: &str,
    name: &str,
    layout: Layout,
    after: Option<&str>,
) -> Result<Value> {
    let ws = ctx.workspace_id().await?;
    let parent_id = ctx.resolve_view_or_workspace_id(&ws, parent).await?;
    not_workspace(&ws, &parent_id, "The parent")?;
    let parent_view = parent_to_write_under(ctx, &ws, &parent_id).await?;
    let sibling = match after {
        Some(after) => Some(sibling_under(ctx, &ws, &parent_view, after).await?),
        None => None,
    };
    let page = NewPage {
        parent: &parent_id,
        name,
        place: sibling.as_deref().map_or(Place::Start, Place::After),
    };
    let (what, body, made) = match layout.of_database() {
        None => {
            let (body, made) = document_page_request(&page);
            ("document", body, made)
        }
        Some(layout) => {
            let database = NewDatabase {
                layout,
                embedded: layout_word(&parent_view) == "page",
            };
            let (body, made) = database_page_request(ctx, &page, &database).await?;
            ("database", body, made)
        }
    };
    create_default(ctx, &ws, what, &body, &made.page_id).await?;
    let mut answer = json!({
        "view_id": made.page_id,
        "name": name,
        "parent_view_id": parent_id,
        "prev_view_id": sibling,
    });
    if let (Some(view), Some(database)) = (made.view_id, made.database_id) {
        answer["database_view_id"] = json!(view);
        answer["database_id"] = json!(database);
    }
    Ok(answer)
}

async fn parent_to_write_under(ctx: &Ctx, ws: &str, id: &str) -> Result<Value> {
    let parent = ctx.open_view_with_children(ws, id).await?;
    if !parent.can_write {
        return Err(Error::Validation(format!(
            "Page {id} is shared with you to read, not to edit, so no page can be put under it. \
             Ask the person who shared it for \"can edit\"."
        )));
    }
    Ok(parent.view)
}

async fn sibling_under(ctx: &Ctx, ws: &str, parent: &Value, after: &str) -> Result<String> {
    let trimmed = after.trim_matches('/');
    let id = if trimmed.contains('/') || is_uuid(trimmed) {
        ctx.resolve_view_id(ws, after).await?
    } else {
        str_field(&resolve_in_tree(parent, Some(trimmed))?, "view_id", "").to_string()
    };
    let is_a_child = parent
        .get("children")
        .and_then(Value::as_array)
        .is_some_and(|children| {
            children
                .iter()
                .any(|child| child.get("view_id").and_then(Value::as_str) == Some(&id))
        });
    if !is_a_child {
        return Err(Error::Validation(format!(
            "{after} is not a page right under {}, so the page cannot go after it. \
             See the pages under it with `appf ls`.",
            str_field(parent, "view_id", "the parent")
        )));
    }
    Ok(id)
}

pub fn created_lines(made: &Value) -> Vec<String> {
    let mut lines = vec![str_field(made, "view_id", "(no view id)").to_string()];
    for (key, word) in [("database_view_id", "view"), ("database_id", "database")] {
        if let Some(id) = made.get(key).and_then(Value::as_str) {
            lines.push(format!("{word} {id}"));
        }
    }
    lines
}

pub async fn page_create(
    ctx: &Ctx,
    parent: &str,
    name: &str,
    layout: Layout,
    after: Option<&str>,
) -> Result<()> {
    let made = create_page(ctx, parent, name, layout, after).await?;
    if ctx.json {
        print_json(&made);
        return Ok(());
    }
    for line in created_lines(&made) {
        println!("{}", term_safe_line(&line));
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
    if has_uncounted_children(&view) {
        read_the_children(ctx, &ws, &id, &mut view).await;
    }
    Ok(view)
}

fn count_of_children(view: &Value) -> usize {
    view.get("children")
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

fn has_uncounted_children(view: &Value) -> bool {
    count_of_children(view) == 0 && view.get("has_children").and_then(Value::as_bool) == Some(true)
}

async fn read_the_children(ctx: &Ctx, ws: &str, id: &str, view: &mut Value) {
    let Ok(open) = ctx.open_view_with_children(ws, id).await else {
        return;
    };
    let children = open.view.get("children").filter(|list| list.is_array());
    if let (Some(children), Some(map)) = (children, view.as_object_mut()) {
        let has_children = count_of_children(&open.view) > 0;
        map.insert("children".into(), children.clone());
        map.insert("has_children".into(), json!(has_children));
    }
}

pub fn info_lines(view: &Value) -> Vec<String> {
    let flag = |key: &str| match view.get(key).and_then(Value::as_bool) {
        Some(true) => "yes",
        _ => "no",
    };
    let children = if has_uncounted_children(view) {
        "some, but they could not be read".to_string()
    } else {
        count_of_children(view).to_string()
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

async fn is_inside(ctx: &Ctx, ws: &str, page: &str, view: &str) -> Result<bool> {
    let tree = ctx.folder_tree(ws).await?;
    if find_view(&tree, page).is_some_and(|node| find_view(node, view).is_some()) {
        return Ok(true);
    }
    let mut passed = HashSet::new();
    let mut at = view.to_string();
    while find_view(&tree, &at).is_none() && passed.insert(at.clone()) {
        at = match ctx.open_view(ws, &at).await {
            Ok(open) => str_field(&open.view, "parent_view_id", "").to_string(),
            Err(e) if e.is_server_failure() => return Err(e),
            Err(_) => return Ok(false),
        };
        if at == page {
            return Ok(true);
        }
        if at.is_empty() || at == ws {
            return Ok(false);
        }
    }
    Ok(find_view(&tree, page).is_some_and(|node| find_view(node, &at).is_some()))
}

async fn refuse_a_place_inside_itself(ctx: &Ctx, ws: &str, page: &str, parent: &str) -> Result<()> {
    if parent == page {
        return Err(Error::Validation(
            "A page cannot go into itself. Nothing was changed.".into(),
        ));
    }
    if is_inside(ctx, ws, page, parent).await? {
        return Err(Error::Validation(format!(
            "{parent} is inside {page}, and a page cannot go into a page inside it. \
             Nothing was changed."
        )));
    }
    Ok(())
}

pub async fn page_move(ctx: &Ctx, path: &str, new_parent: &str, after: Option<&str>) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_id(&ws, path).await?;
    let parent_id = ctx.resolve_view_or_workspace_id(&ws, new_parent).await?;
    not_workspace(&ws, &parent_id, "The new parent")?;
    refuse_a_place_inside_itself(ctx, &ws, &id, &parent_id).await?;
    let prev = match after {
        Some(after) => {
            let parent_view = parent_to_write_under(ctx, &ws, &parent_id).await?;
            let sibling = sibling_under(ctx, &ws, &parent_view, after).await?;
            if sibling == id {
                return Err(Error::Validation(
                    "A page cannot go after itself. Nothing was changed.".into(),
                ));
            }
            Some(sibling)
        }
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

async fn views_of_database(ctx: &Ctx, ws: &str, id: &str) -> Vec<String> {
    let databases = ctx
        .get(&format!("/api/workspace/{ws}/database"), &[])
        .await
        .unwrap_or_default();
    databases
        .as_array()
        .into_iter()
        .flatten()
        .filter(|database| str_field(database, "id", "").eq_ignore_ascii_case(id))
        .filter_map(|database| database.get("views")?.as_array())
        .flatten()
        .map(|view| str_field(view, "view_id", "").to_string())
        .filter(|view| !view.is_empty())
        .collect()
}

async fn no_page_to_trash(ctx: &Ctx, ws: &str, id: &str) -> Error {
    let views = views_of_database(ctx, ws, id).await;
    Error::Validation(if views.is_empty() {
        format!("There is no page {id} in this workspace. Nothing was moved to the trash.")
    } else {
        format!(
            "{id} is the id of a database, not of a page. Nothing was moved to the trash. \
             Give the id of its view: {}.",
            views.join(" or ")
        )
    })
}

async fn is_in_trash(ctx: &Ctx, ws: &str, id: &str) -> Result<bool> {
    let trash = ctx.get(&format!("/api/workspace/{ws}/trash"), &[]).await?;
    Ok(trash_views(&trash)
        .iter()
        .any(|view| str_field(view, "view_id", "").eq_ignore_ascii_case(id)))
}

async fn why_not_to_trash(ctx: &Ctx, ws: &str, id: &str, refused: Error) -> Error {
    if !refused.is_not_found() && !refused.is_refused() {
        return refused;
    }
    match is_in_trash(ctx, ws, id).await {
        Ok(true) => Error::Validation(format!(
            "The page {id} is already in the trash. Nothing was changed."
        )),
        Ok(false) if refused.is_not_found() => no_page_to_trash(ctx, ws, id).await,
        _ => Error::Validation(format!(
            "The server does not let you open {id}. It is in the trash or inside a page that is \
             in the trash, or it is not shared with you, or no page has this id. \
             Nothing was moved to the trash."
        )),
    }
}

pub async fn page_trash(ctx: &Ctx, path: &str) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let id = ctx.resolve_view_or_workspace_id(&ws, path).await?;
    not_workspace(&ws, &id, "The page")?;
    if let Err(e) = ctx.open_view(&ws, &id).await {
        return Err(why_not_to_trash(ctx, &ws, &id, e).await);
    }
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
