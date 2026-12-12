use appf_core::output::{print_json, print_table, str_field, term_safe_line};
use appf_core::{Ctx, Result};
use serde_json::Value;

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
        Some(1) => "grid".into(),
        Some(2) => "board".into(),
        Some(3) => "calendar".into(),
        Some(4) => "chat".into(),
        Some(n) => format!("layout{n}"),
    }
}

fn children(view: &Value) -> Vec<Value> {
    view.get("children")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub async fn ls(ctx: &Ctx, path: Option<&str>) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let node = ctx.resolve_path(&ws, path).await?;
    let kids = children(&node);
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
            "{:<8} {}  {}",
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
        tree_lines(&kid, indent + 1, max_depth, out);
    }
}

pub fn render_tree(node: &Value, depth: Option<usize>) -> Vec<String> {
    let mut out = Vec::new();
    tree_lines(node, 0, depth, &mut out);
    out
}

fn cut_depth(node: &Value, level: usize, depth: usize) -> Value {
    let mut copy = node.clone();
    if let Some(map) = copy.as_object_mut() {
        if level >= depth {
            map.insert("children".into(), Value::Array(vec![]));
        } else {
            let kids: Vec<Value> = children(node)
                .iter()
                .map(|k| cut_depth(k, level + 1, depth))
                .collect();
            map.insert("children".into(), Value::Array(kids));
        }
    }
    copy
}

pub async fn tree(ctx: &Ctx, path: Option<&str>, depth: Option<usize>) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let node = ctx.resolve_path(&ws, path).await?;
    if ctx.json {
        match depth {
            Some(d) => print_json(&cut_depth(&node, 0, d)),
            None => print_json(&node),
        }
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
    let list = match &hits {
        Value::Array(a) => a.clone(),
        other => other
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    };
    if list.is_empty() {
        println!("(no results)");
        return Ok(());
    }
    for hit in &list {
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

pub async fn space_list(ctx: &Ctx) -> Result<()> {
    let ws = ctx.workspace_id().await?;
    let root = ctx.resolve_path(&ws, None).await?;
    let spaces: Vec<Value> = children(&root)
        .into_iter()
        .filter(|c| layout_word(c) == "space")
        .map(|mut c| {
            if let Some(m) = c.as_object_mut() {
                m.remove("children");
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
            let private = if s.get("is_private").and_then(Value::as_bool) == Some(true) {
                "private"
            } else {
                "shared"
            };
            vec![
                str_field(s, "view_id", "?").to_string(),
                private.to_string(),
                str_field(s, "name", "").to_string(),
            ]
        })
        .collect();
    print_table(&["VIEW ID", "ACCESS", "NAME"], &rows);
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::render_tree;

    #[test]
    fn tree_line_for_a_hostile_name_stays_on_one_line_without_control_characters() {
        let node = json!({
            "view_id": "id\u{1b}[2J", "name": "Space\nfake line\u{9b}31m", "layout": 0,
            "children": [{"view_id": "kid\u{7f}", "name": "Café 😀\ttab", "layout": 0, "children": []}],
        });
        let lines = render_tree(&node, None);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("Space fake line\u{fffd}31m  (id\u{fffd}[2J)"), "{:?}", lines[0]);
        assert!(lines[1].ends_with("Café 😀 tab  (kid\u{fffd})"), "{:?}", lines[1]);
        for line in &lines {
            assert!(!line.chars().any(char::is_control), "{line:?}");
        }
    }
}
