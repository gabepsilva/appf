use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::delta::DeltaOp;
use crate::markdown::Block;

const KEPT_AS_WRITTEN: [&str; 3] = ["code", "formula", "mention"];

fn address_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:[a-z][a-z0-9+.-]*://|www\.|mailto:)\S*")
            .expect("ADDRESS_PATTERN must compile")
    })
}

pub fn typed_symbols(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for address in address_pattern().find_iter(text) {
        type_into(&mut out, &text[from..address.start()]);
        out.push_str(address.as_str());
        from = address.end();
    }
    type_into(&mut out, &text[from..]);
    out
}

fn type_into(out: &mut String, text: &str) {
    let start = out.len();
    for ch in text.chars() {
        let before = out[start..].chars().next_back();
        let symbol = match (before, ch) {
            (Some('-'), '-') => Some('—'),
            (Some('='), '>') => Some('⇒'),
            (Some('-'), '>') => Some('→'),
            _ => None,
        };
        match symbol {
            Some(symbol) => {
                out.pop();
                out.push(symbol);
            }
            None => out.push(ch),
        }
    }
}

fn is_kept_as_written(attributes: Option<&serde_json::Map<String, Value>>) -> bool {
    attributes.is_some_and(|attributes| {
        KEPT_AS_WRITTEN
            .iter()
            .any(|key| attributes.get(*key).is_some_and(|value| !value.is_null()))
    })
}

pub fn ops_with_typed_symbols(ops: &mut [DeltaOp]) {
    for op in ops {
        if !is_kept_as_written(op.attributes.as_ref()) {
            op.insert = typed_symbols(&op.insert);
        }
    }
}

fn delta_with_typed_symbols(delta: &mut Value) {
    for op in delta.as_array_mut().into_iter().flatten() {
        let kept = is_kept_as_written(op.get("attributes").and_then(Value::as_object));
        if let (false, Some(Value::String(insert))) = (kept, op.get_mut("insert")) {
            *insert = typed_symbols(insert);
        }
    }
}

pub fn blocks_with_typed_symbols(blocks: &mut [Block]) {
    for block in blocks {
        if block.ty != "code" {
            if let Some(delta) = block.data.get_mut("delta") {
                delta_with_typed_symbols(delta);
            }
        }
        blocks_with_typed_symbols(&mut block.children);
    }
}
