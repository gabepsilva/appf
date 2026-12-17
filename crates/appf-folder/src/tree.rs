use appf_core::output::{database_layout, print_json, print_table, str_field, term_safe_line};
use appf_core::{Ctx, Result};
use serde_json::Value;

use crate::space::space_look_text;

pub fn layout_word(view: &Value) -> String {
    let is_space = view.get("is_space").and_then(Value::as_bool) == Some(true)
        || view
            .get("extra")
            .and_then(|e| e.get("is_space"))
            .and_then(Value::as_bool)
            == Some(true);
    if is_space {
        return "space".into();
    }
    match view.get("layout").and_then(Value::as_i64) {
        None | Some(0) => "page".into(),
        Some(4) => "chat".into(),
        Some(n) => database_layout(n).map_or_else(|| format!("layout{n}"), str::to_string),
    }
}

fn children(view: &Value) -> &[Value] {
    view.get("children")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn take_children(view: &mut Value) -> Vec<Value> {
    match view.get_mut("children").map(Value::take) {
        Some(Value::Array(kids)) => kids,
        _ => Vec::new(),
    }
}

pub async fn ls(ctx: &Ctx, path: Option<&str>) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let mut node = ctx.resolve_path(&ws, path).await?;
    let kids = take_children(&mut node);
    if ctx.json {
        print_json(&Value::Array(kids));
        return Ok(());
    }
    if kids.is_empty() {
        println!("(empty)");
        return Ok(());
    }
    for kid in &kids {
        println!(
            "{:<9} {}  {}",
            layout_word(kid),
            term_safe_line(str_field(kid, "view_id", "?")),
            term_safe_line(str_field(kid, "name", ""))
        );
    }
    Ok(())
}

fn tree_lines(view: &Value, indent: usize, max_depth: Option<usize>, out: &mut Vec<String>) {
    out.push(format!(
        "{}[{}] {}  ({})",
        "  ".repeat(indent),
        layout_word(view),
        term_safe_line(str_field(view, "name", "")),
        term_safe_line(str_field(view, "view_id", "?"))
    ));
    if max_depth.is_some_and(|d| indent >= d) {
        return;
    }
    for kid in children(view) {
        tree_lines(kid, indent + 1, max_depth, out);
    }
}

pub fn render_tree(node: &Value, depth: Option<usize>) -> Vec<String> {
    let mut out = Vec::new();
    tree_lines(node, 0, depth, &mut out);
    out
}

fn cut_depth(node: &mut Value, level: usize, depth: usize) {
    let Some(map) = node.as_object_mut() else {
        return;
    };
    match map.get_mut("children").and_then(Value::as_array_mut) {
        Some(kids) if level < depth => kids
            .iter_mut()
            .for_each(|kid| cut_depth(kid, level + 1, depth)),
        _ => {
            map.insert("children".into(), Value::Array(vec![]));
        }
    }
}

pub async fn tree(ctx: &Ctx, path: Option<&str>, depth: Option<usize>) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let mut node = ctx.resolve_path(&ws, path).await?;
    if ctx.json {
        if let Some(d) = depth {
            cut_depth(&mut node, 0, d);
        }
        print_json(&node);
    } else {
        for line in render_tree(&node, depth) {
            println!("{line}");
        }
    }
    Ok(())
}

pub async fn search(ctx: &Ctx, query: &str, limit: u32) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let hits = ctx
        .get(
            &format!("/api/search/{ws}"),
            &[
                ("query", query.to_string()),
                ("limit", limit.to_string()),
                ("preview_size", "180".to_string()),
            ],
        )
        .await?;
    if ctx.json {
        print_json(&hits);
        return Ok(());
    }
    let list: &[Value] = match &hits {
        Value::Array(a) => a,
        other => other
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default(),
    };
    if list.is_empty() {
        println!("(no results)");
        return Ok(());
    }
    for hit in list {
        let text = hit
            .get("preview")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| hit.get("title").and_then(Value::as_str))
            .unwrap_or("");
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        println!(
            "{}  {}",
            term_safe_line(str_field(hit, "object_id", "?")),
            term_safe_line(&text)
        );
    }
    Ok(())
}

pub fn space_access_word(space: &Value) -> &str {
    match space
        .pointer("/permission/visibility")
        .and_then(Value::as_str)
    {
        Some(visibility) => visibility,
        None if space.get("is_private").and_then(Value::as_bool) == Some(true) => "private",
        None => "public",
    }
}

pub async fn space_list(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let mut root = ctx.resolve_path(&ws, None).await?;
    let permissions = ctx.get(&format!("/api/workspace/{ws}/spaces"), &[]).await?;
    let permission_of = |id: &str| {
        permissions
            .get("spaces")
            .and_then(Value::as_array)
            .and_then(|spaces| {
                spaces
                    .iter()
                    .find(|space| str_field(space, "space_id", "") == id)
            })
            .and_then(|space| space.get("permission"))
            .cloned()
    };
    let spaces: Vec<Value> = take_children(&mut root)
        .into_iter()
        .filter(|c| layout_word(c) == "space")
        .map(|mut c| {
            let permission = permission_of(str_field(&c, "view_id", ""));
            if let Some(m) = c.as_object_mut() {
                m.remove("children");
                if let Some(permission) = permission {
                    m.insert("permission".into(), permission);
                }
            }
            c
        })
        .collect();
    if ctx.json {
        print_json(&Value::Array(spaces));
        return Ok(());
    }
    if spaces.is_empty() {
        println!("(no spaces)");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = spaces
        .iter()
        .map(|s| {
            vec![
                str_field(s, "view_id", "?").to_string(),
                space_access_word(s).to_string(),
                term_safe_line(&space_look_text(s.get("extra").unwrap_or(&Value::Null))),
                term_safe_line(str_field(s, "name", "")),
            ]
        })
        .collect();
    print_table(&["VIEW ID", "ACCESS", "ICON", "NAME"], &rows);
    Ok(())
}

pub fn recent_in_viewed_order(views: &[Value]) -> Vec<Value> {
    let mut sorted = views.to_vec();
    sorted
        .sort_by(|a, b| str_field(b, "last_viewed_at", "").cmp(str_field(a, "last_viewed_at", "")));
    sorted
}

pub async fn recent_list(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let data = ctx.get(&format!("/api/workspace/{ws}/recent"), &[]).await?;
    let views = data
        .get("views")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let sorted = recent_in_viewed_order(views);
    if ctx.json {
        print_json(&Value::Array(sorted));
        return Ok(());
    }
    if sorted.is_empty() {
        println!("(no recent pages)");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = sorted
        .iter()
        .map(|view| {
            vec![
                str_field(view, "view_id", "?").to_string(),
                layout_word(view),
                str_field(view, "last_viewed_at", "-").to_string(),
                term_safe_line(str_field(view, "name", "")),
            ]
        })
        .collect();
    print_table(&["VIEW ID", "TYPE", "VIEWED", "NAME"], &rows);
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{cut_depth, render_tree, take_children};

    #[test]
    fn tree_line_for_a_hostile_name_stays_on_one_line_without_control_characters() {
        let node = json!({
            "view_id": "id\u{1b}[2J", "name": "Space\nfake line\u{9b}31m", "layout": 0,
            "children": [{"view_id": "kid\u{7f}", "name": "Café 😀\ttab", "layout": 0, "children": []}],
        });
        let lines = render_tree(&node, None);
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].ends_with("Space fake line\u{fffd}31m  (id\u{fffd}[2J)"),
            "{:?}",
            lines[0]
        );
        assert!(
            lines[1].ends_with("Café 😀 tab  (kid\u{fffd})"),
            "{:?}",
            lines[1]
        );
        for line in &lines {
            assert!(!line.chars().any(char::is_control), "{line:?}");
        }
    }

    #[test]
    fn cut_depth_empties_the_children_below_the_depth_and_keeps_every_other_field() {
        let mut node = json!({
            "view_id": "root", "name": "Root",
            "children": [
                {"view_id": "a", "extra": {"is_space": true}, "children": [
                    {"view_id": "a1", "children": [{"view_id": "a1x", "children": []}]},
                ]},
                {"view_id": "b"},
                "not a view",
            ],
        });
        cut_depth(&mut node, 0, 2);
        assert_eq!(
            node,
            json!({
                "view_id": "root", "name": "Root",
                "children": [
                    {"view_id": "a", "extra": {"is_space": true}, "children": [
                        {"view_id": "a1", "children": []},
                    ]},
                    {"view_id": "b", "children": []},
                    "not a view",
                ],
            })
        );
        cut_depth(&mut node, 0, 0);
        assert_eq!(
            node,
            json!({"view_id": "root", "name": "Root", "children": []})
        );
    }

    #[test]
    fn take_children_gives_the_child_views_and_nothing_for_a_view_without_a_list() {
        let mut node = json!({"view_id": "root", "children": [{"view_id": "a"}, {"view_id": "b"}]});
        assert_eq!(
            take_children(&mut node),
            vec![json!({"view_id": "a"}), json!({"view_id": "b"})]
        );
        assert!(take_children(&mut json!({"view_id": "leaf"})).is_empty());
        assert!(take_children(&mut json!({"view_id": "odd", "children": "none"})).is_empty());
    }
}
