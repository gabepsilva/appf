use std::borrow::Cow;

use serde_json::Value;

pub fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
    );
}

pub fn str_field<'a>(value: &'a Value, key: &str, default: &'a str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or(default)
}

pub fn reorders_or_hides_text(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{180E}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

pub fn term_safe(text: &str) -> Cow<'_, str> {
    let hostile =
        |ch: char| (ch.is_control() && ch != '\n' && ch != '\t') || reorders_or_hides_text(ch);
    if text.chars().any(hostile) {
        Cow::Owned(
            text.chars()
                .map(|ch| if hostile(ch) { '\u{FFFD}' } else { ch })
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    }
}

pub fn term_safe_line(text: &str) -> String {
    term_safe(text).replace(['\n', '\t'], " ")
}

pub fn table_lines(headers: &[&str], rows: &[Vec<String>]) -> Vec<String> {
    let headers: Vec<String> = headers.iter().map(|h| term_safe_line(h)).collect();
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| row.iter().map(|cell| term_safe_line(cell)).collect())
        .collect();
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            if i < widths.len() {
                widths[i] = widths[i].max(cell.chars().count());
            }
        }
    }
    let line = |cells: &[String]| {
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
        out.trim_end().to_string()
    };
    let mut lines = vec![line(&headers)];
    lines.extend(rows.iter().map(|row| line(row)));
    lines
}

pub fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    for line in table_lines(headers, rows) {
        println!("{line}");
    }
}

pub fn database_layout(layout: i64) -> Option<&'static str> {
    Some(match layout {
        1 => "grid",
        2 => "board",
        3 => "calendar",
        5 => "chart",
        6 => "list",
        7 => "gallery",
        8 => "feed",
        9 => "form",
        10 => "timeline",
        11 => "dashboard",
        _ => return None,
    })
}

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
        Some(4) => "chat",
        Some(n) => database_layout(n).unwrap_or("view"),
        None => "view",
    }
}
