//! Output helpers shared by every command.

use serde_json::Value;

/// Pretty JSON on stdout.
pub fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
    );
}

/// A string field of a JSON object, or `default`.
pub fn str_field<'a>(value: &'a Value, key: &str, default: &'a str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or(default)
}

/// Print rows as left-aligned columns separated by two spaces.
pub fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i < widths.len() {
                widths[i] = widths[i].max(cell.chars().count());
            }
        }
    }
    let line = |cells: Vec<&str>| {
        let mut out = String::new();
        for (i, cell) in cells.iter().enumerate() {
            if i + 1 == cells.len() {
                out.push_str(cell);
            } else {
                let pad = widths[i].saturating_sub(cell.chars().count()) + 2;
                out.push_str(cell);
                out.push_str(&" ".repeat(pad));
            }
        }
        println!("{}", out.trim_end());
    };
    line(headers.to_vec());
    for row in rows {
        line(row.iter().map(String::as_str).collect());
    }
}

/// The layout number of a folder view as a word.
pub fn layout_name(view: &Value) -> &'static str {
    if view.get("is_space").and_then(Value::as_bool) == Some(true)
        || view
            .get("extra")
            .and_then(|e| e.get("is_space"))
            .and_then(Value::as_bool)
            == Some(true)
    {
        return "space";
    }
    match view.get("layout").and_then(Value::as_i64) {
        Some(0) => "page",
        Some(1) => "grid",
        Some(2) => "board",
        Some(3) => "calendar",
        Some(4) => "chat",
        _ => "view",
    }
}
