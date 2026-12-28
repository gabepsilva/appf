use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Deserialize;
use serde_json::Value;

use crate::collab::{BlockEntry, Document};
use crate::delta::DeltaOp;
use crate::losses::Losses;
use crate::markdown::{
    has_no_inline_markup, parse_rich_text, trim_blank, underscore_needs_escape,
    EMPTY_PARAGRAPH_LINE,
};
use crate::mention::target_of_mention;

fn escape_inline(text: &str) -> String {
    let mut out = String::new();
    push_escaped(&mut out, text);
    out
}

fn push_escaped(out: &mut String, text: &str) {
    out.reserve(text.len());
    let bytes = text.as_bytes();
    let mut copied = 0;
    for (at, &byte) in bytes.iter().enumerate() {
        if !matches!(
            byte,
            b'\\' | b'`' | b'*' | b'_' | b'[' | b']' | b'~' | b'<' | b'\n' | b'\r'
        ) || (byte == b'_' && !underscore_needs_escape(text, at))
        {
            continue;
        }
        if copied < at {
            out.push_str(&text[copied..at]);
        }
        copied = at + 1;
        let tail = &bytes[copied..];
        match byte {
            b'<' if tail.starts_with(b"u>")
                || tail.starts_with(b"/u>")
                || tail.starts_with(b"br") =>
            {
                out.push_str("\\<");
            }
            b'<' => out.push('<'),
            b'\n' => {
                out.push_str("<br>");
                copied += escape_marker_of_next_line(out, &text[copied..]);
            }
            b'\r' => {}
            marker => {
                out.push('\\');
                out.push(char::from(marker));
            }
        }
    }
    out.push_str(&text[copied..]);
}

fn escape_marker_of_next_line(out: &mut String, line: &str) -> usize {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let Some(marker) = leading_block_marker(&line[indent..]) else {
        return 0;
    };
    out.push_str(&line[..indent + marker]);
    out.push('\\');
    indent + marker
}

fn leading_block_marker(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let first = *bytes.first()?;
    if first.is_ascii_digit() {
        let dot = bytes.iter().position(|&b| !b.is_ascii_digit())?;
        return (bytes[dot] == b'.').then_some(dot);
    }
    let escapes = match first {
        b'#' | b'>' | b'$' => true,
        b'-' => matches!(bytes.get(1), None | Some(b' ') | Some(b'-')),
        b'+' => matches!(bytes.get(1), None | Some(b' ')),
        _ => false,
    };
    escapes.then_some(0)
}

fn link_target(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    let (url, last) = match url.strip_suffix('\\') {
        Some(rest) if url.contains("://") => (rest, "%5C"),
        _ => (url, ""),
    };
    let url = match url.strip_prefix('<') {
        Some(rest) => {
            out.push_str("%3C");
            rest
        }
        None => url,
    };
    for ch in url.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            '\t' => out.push_str("%09"),
            ch if ch.is_control() => {}
            ch => out.push(ch),
        }
    }
    out.push_str(last);
    out
}

fn one_line(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn comment_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if matches!(ch, '<' | '>') || (ch == '-' && out.ends_with('-')) {
            continue;
        }
        out.push(ch);
    }
    out.trim().to_string()
}

fn comment(kind: &str, note: &str) -> String {
    format!("<!-- {}: {} -->", comment_text(kind), comment_text(note))
}

fn unsupported(kind: &str) -> String {
    format!("<!-- unsupported block: {} -->", comment_text(kind))
}

fn link(label: &str, target: &str) -> String {
    format!(
        "[{}]({})",
        escape_inline(&one_line(label)),
        link_target(target)
    )
}

type Names = HashMap<String, String>;

fn known_name<'n>(names: Option<&'n Names>, id: &str) -> Option<&'n str> {
    names
        .and_then(|names| names.get(id))
        .map(String::as_str)
        .filter(|name| !name.trim().is_empty())
}

#[derive(Clone, Default)]
struct Segment {
    text: String,
    literal: bool,
    code: bool,
    href: Option<String>,
    strike: bool,
    underline: bool,
    bold: bool,
    italic: bool,
}

impl Segment {
    fn plain(&self) -> bool {
        !self.literal && !self.code
    }

    fn space_only(&self) -> bool {
        self.plain() && self.text.chars().all(char::is_whitespace)
    }
}

#[derive(Clone, Copy)]
enum Mark {
    Link,
    Strike,
    Underline,
    Bold,
    Italic,
}

const MARK_ORDER: [Mark; 5] = [
    Mark::Link,
    Mark::Strike,
    Mark::Underline,
    Mark::Bold,
    Mark::Italic,
];

impl Mark {
    fn on(self, segment: &Segment) -> bool {
        match self {
            Mark::Link => segment.href.is_some(),
            Mark::Strike => segment.strike,
            Mark::Underline => segment.underline,
            Mark::Bold => segment.bold,
            Mark::Italic => segment.italic,
        }
    }

    fn same(self, a: &Segment, b: &Segment) -> bool {
        match self {
            Mark::Link => a.href == b.href,
            _ => self.on(a) == self.on(b),
        }
    }

    fn hoists_spaces(self) -> bool {
        matches!(self, Mark::Strike | Mark::Bold | Mark::Italic)
    }

    fn open(self) -> &'static str {
        match self {
            Mark::Link => "[",
            Mark::Strike => "~~",
            Mark::Underline => "<u>",
            Mark::Bold => "**",
            Mark::Italic => "*",
        }
    }

    fn close(self, segment: &Segment) -> String {
        match self {
            Mark::Link => format!(
                "]({})",
                link_target(segment.href.as_deref().unwrap_or_default())
            ),
            Mark::Underline => "</u>".to_string(),
            _ => self.open().to_string(),
        }
    }
}

struct InlineWriter {
    out: String,
    at_start: bool,
    dollars_left: usize,
}

impl InlineWriter {
    fn raw(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if text.starts_with('[') && self.out.ends_with('@') && !self.out.ends_with("\\@") {
            self.out.insert(self.out.len() - 1, '\\');
        }
        self.dollars_left = self.dollars_left.saturating_sub(dollars_in(text));
        self.out.push_str(text);
        self.at_start = false;
    }

    fn text(&mut self, text: &str) {
        let start = self.out.len();
        if !self.at_start {
            push_escaped(&mut self.out, text);
            self.escape_dollars(start);
            return;
        }
        let rest = text.trim_start_matches([' ', '\t']);
        self.out.push_str(&text[..text.len() - rest.len()]);
        if !rest.is_empty() {
            let start = self.out.len();
            push_escaped(&mut self.out, rest);
            if let Some(marker) = leading_block_marker(&self.out[start..]) {
                self.out.insert(start + marker, '\\');
            }
            self.at_start = false;
        }
        self.escape_dollars(start);
    }

    fn escape_dollars(&mut self, start: usize) {
        if !self.out[start..].contains('$') {
            return;
        }
        let written = self.out.split_off(start);
        let mut chars = written.chars().peekable();
        let mut previous = None;
        while let Some(ch) = chars.next() {
            if ch == '$' {
                self.dollars_left = self.dollars_left.saturating_sub(1);
                let may_open = chars.peek().is_none_or(|next| !next.is_whitespace());
                if self.dollars_left > 0 && may_open && previous != Some('\\') {
                    self.out.push('\\');
                }
            }
            self.out.push(ch);
            previous = Some(ch);
        }
    }

    fn leaf(&mut self, segment: &Segment) {
        if segment.literal {
            self.raw(&segment.text);
        } else if segment.code {
            self.raw(&format!("`{}`", one_line(&segment.text)));
        } else {
            self.text(&segment.text);
        }
    }

    fn run(&mut self, segments: &[Segment], level: usize) {
        let Some(&mark) = MARK_ORDER.get(level) else {
            for segment in segments {
                self.leaf(segment);
            }
            return;
        };
        let mut rest = segments;
        while let Some(head) = rest.first() {
            let len = rest
                .iter()
                .position(|segment| !mark.same(head, segment))
                .unwrap_or(rest.len());
            let (group, tail) = rest.split_at(len);
            rest = tail;
            if !mark.on(head) {
                self.run(group, level + 1);
            } else if !mark.hoists_spaces() {
                self.raw(mark.open());
                self.run(group, level + 1);
                self.raw(&mark.close(head));
            } else {
                self.spaced(mark, group, level);
            }
        }
    }

    fn spaced(&mut self, mark: Mark, group: &[Segment], level: usize) {
        let first = group.iter().position(|segment| !segment.space_only());
        let last = group.iter().rposition(|segment| !segment.space_only());
        let (Some(first), Some(last)) = (first, last) else {
            for segment in group {
                self.text(&segment.text);
            }
            return;
        };
        let mut lead = String::new();
        let mut trail = String::new();
        let mut inner: Vec<Segment> = Vec::with_capacity(last + 1 - first);
        for (at, segment) in group.iter().enumerate() {
            if at < first {
                lead.push_str(&segment.text);
            } else if at > last {
                trail.push_str(&segment.text);
            } else {
                inner.push(segment.clone());
            }
        }
        if let Some(head) = inner.first_mut().filter(|segment| segment.plain()) {
            let cut = head.text.len() - head.text.trim_start().len();
            lead.push_str(&head.text[..cut]);
            head.text.drain(..cut);
        }
        if let Some(tail) = inner.last_mut().filter(|segment| segment.plain()) {
            let keep = tail.text.trim_end().len();
            trail.insert_str(0, &tail.text[keep..]);
            tail.text.truncate(keep);
        }
        self.text(&lead);
        self.raw(mark.open());
        self.run(&inner, level + 1);
        self.raw(mark.open());
        self.text(&trail);
    }
}

fn mention_str<'v>(mention: &'v Value, key: &str) -> &'v str {
    mention.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn date_part(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    let shape = bytes.len() >= 10
        && bytes.iter().take(10).enumerate().all(|(at, b)| {
            if at == 4 || at == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if shape {
        raw.get(..10)
    } else {
        None
    }
}

fn time_part(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    let shape = bytes.len() >= 16
        && matches!(bytes.get(10), Some(b'T') | Some(b' '))
        && bytes.iter().skip(11).take(5).enumerate().all(|(at, b)| {
            if at == 2 {
                *b == b':'
            } else {
                b.is_ascii_digit()
            }
        });
    if shape {
        raw.get(11..16)
    } else {
        None
    }
}

fn date_text(raw: &str, with_time: bool) -> String {
    let Some(date) = date_part(raw) else {
        return escape_inline(&one_line(raw));
    };
    match time_part(raw).filter(|_| with_time) {
        Some(time) if raw.ends_with('Z') => format!("{date} {time} UTC"),
        Some(time) => format!("{date} {time}"),
        None => date.to_string(),
    }
}

fn mention_markdown(mention: &Value, names: Option<&Names>) -> String {
    let shown = shown_mention(mention, names);
    match target_of_mention(mention) {
        Some(target) => format!("@{}", link(&mention_label(mention, names), &target)),
        None => shown,
    }
}

fn mention_label(mention: &Value, names: Option<&Names>) -> String {
    match mention_str(mention, "type") {
        "page" | "childPage" => page_mention_name(mention, names).0.to_string(),
        "date" => date_mention_text(mention),
        "person" => person_name(mention).unwrap_or_default().to_string(),
        _ => external_link_name(mention).to_string(),
    }
}

fn page_mention_name<'m>(mention: &'m Value, names: Option<&'m Names>) -> (&'m str, &'m str) {
    let kind = mention_str(mention, "type");
    let label = mention_str(mention, "label");
    let target = [
        "page_id",
        "row_document_id",
        "database_row_id",
        "row_id",
        "database_view_id",
        "database_id",
    ]
    .into_iter()
    .map(|key| mention_str(mention, key))
    .find(|id| !id.is_empty())
    .unwrap_or_default();
    let stored = mention
        .get("data")
        .and_then(|data| data.get("title"))
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty());
    let fallback = if kind == "childPage" {
        "Sub-page"
    } else {
        "Page"
    };
    let name = known_name(names, target)
        .or(stored)
        .or(Some(label).filter(|label| !label.trim().is_empty()))
        .unwrap_or(fallback);
    (name, target)
}

fn date_mention_text(mention: &Value) -> String {
    let raw = mention_str(mention, "date");
    let with_time = mention.get("include_time").is_some_and(py_truthy);
    let start = date_text(raw, with_time);
    match mention_str(mention, "end") {
        "" => start,
        end => format!("{start} to {}", date_text(end, with_time)),
    }
}

fn person_name(mention: &Value) -> Option<&str> {
    ["person_name", "label", "person_id"]
        .into_iter()
        .map(|key| mention_str(mention, key))
        .find(|name| !name.trim().is_empty())
}

fn external_link_name(mention: &Value) -> &str {
    let label = mention_str(mention, "label");
    Some(mention_str(mention, "link_name"))
        .filter(|name| !name.trim().is_empty())
        .or(Some(label).filter(|label| !label.trim().is_empty()))
        .unwrap_or(mention_str(mention, "url"))
}

fn shown_mention(mention: &Value, names: Option<&Names>) -> String {
    let label = mention_str(mention, "label");
    match mention_str(mention, "type") {
        "page" | "childPage" => {
            let (name, target) = page_mention_name(mention, names);
            if target.is_empty() {
                return escape_inline(&one_line(name));
            }
            let block = mention_str(mention, "block_id");
            if block.is_empty() || mention_str(mention, "page_id").is_empty() {
                link(name, target)
            } else {
                link(name, &format!("{target}#{block}"))
            }
        }
        "date" | "reminder" => {
            if mention_str(mention, "date").is_empty() {
                return comment("mention", "date");
            }
            date_mention_text(mention)
        }
        "externalLink" => {
            let url = mention_str(mention, "url");
            let name = external_link_name(mention);
            if url.is_empty() && name.is_empty() {
                comment("mention", "externalLink")
            } else if url.is_empty() {
                escape_inline(&one_line(name))
            } else {
                link(name, url)
            }
        }
        "person" => match person_name(mention) {
            Some(name) => format!("@{}", escape_inline(&one_line(name))),
            None => comment("mention", "person"),
        },
        _ if !label.trim().is_empty() => escape_inline(&one_line(label)),
        "" => comment("mention", "unknown"),
        other => comment("mention", other),
    }
}

fn segments_of(delta: &[DeltaOp], names: Option<&Names>) -> Vec<Segment> {
    let mut segments = Vec::with_capacity(delta.len());
    for op in delta {
        let attrs = op.attributes.as_ref();
        let attr = |key: &str| attrs.and_then(|attrs| attrs.get(key));
        let flag = |key: &str| attr(key).is_some_and(py_truthy);
        let mut segment = Segment {
            href: attr("href").filter(|v| py_truthy(v)).map(json_to_display),
            strike: flag("strikethrough"),
            underline: flag("underline"),
            bold: flag("bold"),
            italic: flag("italic"),
            ..Segment::default()
        };
        if let Some(mention) = attr("mention").filter(|v| v.is_object()) {
            segment.text = mention_markdown(mention, names);
            segment.literal = true;
        } else if let Some(formula) = attr("formula").filter(|v| py_truthy(v)) {
            segment.text = format!("${}$", one_line(&json_to_display(formula)));
            segment.literal = true;
        } else {
            segment.text = op.insert.clone();
            segment.code = flag("code");
        }
        if !segment.text.is_empty() {
            segments.push(segment);
        }
    }
    segments
}

fn dollars_in(text: &str) -> usize {
    text.bytes().filter(|byte| *byte == b'$').count()
}

fn write_segments(segments: &[Segment]) -> String {
    let mut writer = InlineWriter {
        out: String::new(),
        at_start: true,
        dollars_left: segments
            .iter()
            .map(|segment| dollars_in(&segment.text))
            .sum(),
    };
    writer.run(segments, 0);
    writer.out
}

pub fn delta_to_markdown(delta: &[DeltaOp]) -> String {
    write_segments(&segments_of(delta, None))
}

fn parsed_segments(markdown: &str) -> Vec<Segment> {
    segments_of(&parse_rich_text(markdown), None)
}

fn expected_segments(segments: &[Segment]) -> Vec<Segment> {
    let mut expected = Vec::with_capacity(segments.len());
    for segment in segments {
        let href = segment.href.as_deref().map(link_target);
        if !segment.literal {
            expected.push(Segment {
                href,
                ..segment.clone()
            });
            continue;
        }
        expected.extend(
            parsed_segments(&segment.text)
                .into_iter()
                .map(|part| Segment {
                    href: part.href.or_else(|| href.clone()),
                    strike: part.strike || segment.strike,
                    underline: part.underline || segment.underline,
                    bold: part.bold || segment.bold,
                    italic: part.italic || segment.italic,
                    ..part
                }),
        );
    }
    expected
}

#[derive(PartialEq)]
struct Glyph {
    ch: char,
    link: usize,
    code: bool,
    marks: [bool; 4],
}

fn link_numbers<'s>(segments: &'s [Segment], known: &mut HashMap<&'s str, usize>) -> Vec<usize> {
    segments
        .iter()
        .map(|segment| match segment.href.as_deref() {
            None => 0,
            Some(href) => {
                let next = known.len() + 1;
                *known.entry(href).or_insert(next)
            }
        })
        .collect()
}

fn glyphs<'s>(segments: &'s [Segment], links: &'s [usize]) -> impl Iterator<Item = Glyph> + 's {
    segments.iter().zip(links).flat_map(|(segment, link)| {
        let visible_marks = [
            segment.strike,
            segment.underline,
            segment.bold,
            segment.italic,
        ];
        shown_chars(&segment.text).map(move |ch| Glyph {
            ch,
            link: *link,
            code: segment.code,
            marks: if ch.is_whitespace() {
                [false; 4]
            } else {
                visible_marks
            },
        })
    })
}

fn shown_chars(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars()
        .filter(|ch| *ch != '\r')
        .map(|ch| if ch == '\t' { ' ' } else { ch })
}

fn style_comes_back(segments: &[Segment], markdown: &str) -> bool {
    let unstyled =
        |segment: &Segment| segment.plain() && !MARK_ORDER.iter().any(|mark| mark.on(segment));
    if has_no_inline_markup(markdown) && segments.iter().all(unstyled) {
        let written = segments
            .iter()
            .flat_map(|segment| shown_chars(&segment.text));
        return written.eq(shown_chars(markdown));
    }
    let expected = expected_segments(segments);
    let parsed = parsed_segments(markdown);
    let mut known = HashMap::new();
    let expected_links = link_numbers(&expected, &mut known);
    let parsed_links = link_numbers(&parsed, &mut known);
    glyphs(&expected, &expected_links).eq(glyphs(&parsed, &parsed_links))
}

fn attribute<'d>(op: &'d DeltaOp, key: &str) -> Option<&'d Value> {
    op.attributes
        .as_ref()?
        .get(key)
        .filter(|value| py_truthy(value))
}

fn runs<'d, K: PartialEq + Copy>(
    delta: &'d [DeltaOp],
    key_of: impl Fn(&'d DeltaOp) -> Option<K>,
) -> Vec<K> {
    let mut found = Vec::new();
    let mut last = None;
    for op in delta {
        let key = key_of(op);
        if key != last {
            found.extend(key);
        }
        last = key;
    }
    found
}

fn colour_of<'d>(op: &'d DeltaOp, keys: [&str; 2]) -> Option<&'d Value> {
    keys.into_iter()
        .filter_map(|key| attribute(op, key))
        .find(|value| is_colour(value))
}

fn mention_kind(mention: &Value) -> &'static str {
    match mention_str(mention, "type") {
        "page" | "childPage" => "page mention",
        "reminder" => "reminder",
        "date" if !mention_str(mention, "reminder_id").is_empty() => "reminder",
        "date" => "date mention",
        "person" => "person mention",
        "externalLink" => "external link mention",
        _ => "mention",
    }
}

const KNOWN_ATTRIBUTES: [&str; 18] = [
    "bold",
    "italic",
    "underline",
    "strikethrough",
    "code",
    "href",
    "mention",
    "formula",
    "reference",
    "af_text_color",
    "font_color",
    "af_background_color",
    "bg_color",
    "font_family",
    "font_size",
    "comment-ids",
    "autoComplete",
    "transparent",
];

fn unknown_attribute(op: &DeltaOp) -> Option<&str> {
    op.attributes
        .as_ref()?
        .iter()
        .find(|(key, value)| py_truthy(value) && !KNOWN_ATTRIBUTES.contains(&key.as_str()))
        .map(|(key, _)| key.as_str())
}

fn record_inline_losses(losses: &mut Losses, delta: &[DeltaOp]) {
    record_inline_objects(losses, delta);
    record_unwritten_styles(losses, delta);
}

pub fn inline_objects(delta: &[DeltaOp]) -> Losses {
    let mut found = Losses::default();
    record_inline_objects(&mut found, delta);
    found
}

fn written_mention_kind(mention: &Value) -> &'static str {
    match mention_str(mention, "type") {
        "childPage" => "sub-page mention",
        "page" => "page mention",
        "date" => "date mention",
        "person" => "person mention",
        _ => "external link mention",
    }
}

pub fn writable_inline_objects(delta: &[DeltaOp]) -> Losses {
    let mut found = Losses::default();
    let mention = |op| attribute(op, "mention").filter(|mention| mention.is_object());
    let writable = |op| mention(op).filter(|mention| target_of_mention(mention).is_some());
    for mention in runs(delta, writable) {
        found.record(written_mention_kind(mention));
    }
    let plain = |op| mention(op).is_none();
    for _ in runs(delta, |op| attribute(op, "formula").filter(|_| plain(op))) {
        found.record("formula in text");
    }
    found
}

pub fn unwritable_inline_objects(delta: &[DeltaOp]) -> Losses {
    let mut found = Losses::default();
    let mention = |op| attribute(op, "mention").filter(|mention| mention.is_object());
    let fixed = |op| mention(op).filter(|mention| target_of_mention(mention).is_none());
    for mention in runs(delta, fixed) {
        found.record(mention_kind(mention));
    }
    for _ in runs(delta, |op| attribute(op, "reference")) {
        found.record("block reference");
    }
    found
}

fn record_inline_objects(losses: &mut Losses, delta: &[DeltaOp]) {
    losses.add(&unwritable_inline_objects(delta));
}

fn record_unwritten_styles(losses: &mut Losses, delta: &[DeltaOp]) {
    let colours = |op| {
        let text = colour_of(op, ["af_text_color", "font_color"]);
        let background = colour_of(op, ["af_background_color", "bg_color"]);
        (text.is_some() || background.is_some()).then_some((text, background))
    };
    for _ in runs(delta, colours) {
        losses.record("colour");
    }
    for _ in runs(delta, |op| attribute(op, "font_family")) {
        losses.record("font");
    }
    for _ in runs(delta, |op| attribute(op, "font_size")) {
        losses.record("text size");
    }
    for _ in runs(delta, unknown_attribute) {
        losses.record("other text style");
    }
}

fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_none_or(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn json_to_display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn data_str(data: &Value, key: &str) -> String {
    data.get(key).map(json_to_display).unwrap_or_default()
}

fn data_index(data: &Value, key: &str) -> Option<u64> {
    match data.get(key)? {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub fn document_to_markdown(document: &Document, title: Option<&str>) -> String {
    render_document(document, title, None).markdown
}

pub fn document_to_markdown_with_names(
    document: &Document,
    title: Option<&str>,
    names: &HashMap<String, String>,
) -> String {
    render_document(document, title, Some(names)).markdown
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    pub markdown: String,
    pub losses: Losses,
}

pub fn render_with_losses(
    document: &Document,
    title: Option<&str>,
    names: &HashMap<String, String>,
) -> Rendered {
    render_document(document, title, Some(names))
}

pub fn names_other_views(document: &Document) -> bool {
    let is_view_block =
        |ty: &str| matches!(ty, "sub_page" | "linked_page") || is_database_block(ty);
    let mentions_a_page = |op: &DeltaOp| {
        op.attributes
            .as_ref()
            .and_then(|attributes| attributes.get("mention"))
            .is_some_and(|mention| matches!(mention_str(mention, "type"), "page" | "childPage"))
    };
    document.blocks.values().any(|block| {
        is_view_block(&block.ty)
            || block
                .data
                .get("delta")
                .and_then(|delta| Vec::<DeltaOp>::deserialize(delta).ok())
                .is_some_and(|delta| delta.iter().any(mentions_a_page))
    }) || document.text_map.values().flatten().any(mentions_a_page)
}

fn render_document(document: &Document, title: Option<&str>, names: Option<&Names>) -> Rendered {
    let mut renderer = Renderer {
        document,
        names,
        lines: Vec::new(),
        last_blank: false,
        seen: HashSet::from([document.page_id.as_str()]),
        losses: Losses::default(),
        comments: HashSet::new(),
    };
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        renderer.line("", format!("# {title}"));
        renderer.blank("");
    }

    let root_children = document
        .blocks
        .get(&document.page_id)
        .and_then(|b| document.children_map.get(b.children.as_str()))
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if !renderer.is_only_an_empty_paragraph(root_children) {
        renderer.render(root_children, "", 0, false, None);
    }

    while matches!(renderer.lines.last(), Some(line) if line.is_empty()) {
        renderer.lines.pop();
    }
    let length: usize = renderer.lines.iter().map(|line| line.len() + 1).sum();
    let mut markdown = String::with_capacity(length.max(1));
    for line in renderer.lines {
        markdown.push_str(&line);
        markdown.push('\n');
    }
    if markdown.is_empty() {
        markdown.push('\n');
    }
    Rendered {
        markdown,
        losses: renderer.losses,
    }
}

const MAX_NESTING: usize = 256;

fn prints_empty_paragraph(prefix: &str, place: Option<&'static str>) -> bool {
    !prefix.contains('>') && matches!(place, None | Some(INDENTED))
}

fn not_read_as_empty_paragraph(text: String) -> String {
    if trim_blank(&text) == EMPTY_PARAGRAPH_LINE {
        text.replacen('&', "\\&", 1)
    } else {
        text
    }
}

fn marked(marker: &str, text: &str) -> String {
    if text.is_empty() {
        marker.to_string()
    } else {
        format!("{marker} {text}")
    }
}

pub fn is_database_block(ty: &str) -> bool {
    database_label(ty).is_some()
}

fn database_label(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "grid" => "Grid database",
        "board" => "Board database",
        "calendar" => "Calendar database",
        "list" => "List database",
        "chart" => "Chart database",
        "gallery" => "Gallery database",
        "feed" => "Feed database",
        "timeline" => "Timeline database",
        "dashboard" => "Dashboard database",
        _ => return None,
    })
}

const IN_QUOTE: &str = "block inside a quote or callout";
const IN_CELL: &str = "block inside a table cell";
const UNDER_A_BLOCK_IN_A_CELL: &str = "block under a block inside a table cell";
const INDENTED: &str = "indented block";

fn lost_kind(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "page" | "paragraph" | "heading" | "bulleted_list" | "numbered_list" | "todo_list"
        | "quote" | "code" | "divider" | "image" | "math_equation" | "simple_table" | "table"
        | "simple_column" => return None,
        "toggle_list" => "toggle",
        "callout" => "callout",
        "simple_columns" => "column layout",
        "video" => "video",
        "audio" => "audio clip",
        "file" => "file attachment",
        "pdf" => "PDF",
        "google_drive" => "Google Drive file",
        "link_preview" => "link preview",
        "multi_image" => "photo gallery",
        "outline" => "table of contents",
        "sub_page" => "sub-page link",
        "linked_page" => "page link",
        _ if is_database_block(ty) => "embedded database",
        _ => "unsupported block",
    })
}

fn place_of_children(ty: &str, place: Option<&'static str>) -> Option<&'static str> {
    match (place, ty) {
        (Some(IN_QUOTE), _) => place,
        (Some(IN_CELL | UNDER_A_BLOCK_IN_A_CELL), _) => Some(UNDER_A_BLOCK_IN_A_CELL),
        (_, "quote" | "callout") => Some(IN_QUOTE),
        (_, "paragraph" | "heading" | "code" | "divider" | "image" | "math_equation") => {
            Some(INDENTED)
        }
        _ => None,
    }
}

fn displaced_from(place: Option<&'static str>, ty: &str) -> Option<&'static str> {
    match place {
        Some(IN_CELL) if writes_into_a_cell(ty) => None,
        Some(UNDER_A_BLOCK_IN_A_CELL) => Some(IN_CELL),
        other => other,
    }
}

fn writes_into_a_cell(ty: &str) -> bool {
    matches!(
        ty,
        "paragraph" | "todo_list" | "bulleted_list" | "numbered_list"
    )
}

fn is_colour(value: &Value) -> bool {
    let Value::String(colour) = value else {
        return false;
    };
    let colour = colour.trim();
    let see_through = colour.eq_ignore_ascii_case("transparent")
        || (colour.len() == 10 && colour.starts_with("0x00"));
    !colour.is_empty() && !see_through
}

fn any_entry(data: &Value, keys: &[&str], hit: impl Fn(&Value) -> bool) -> bool {
    keys.iter()
        .filter_map(|key| data.get(key).and_then(Value::as_object))
        .flat_map(|entries| entries.values())
        .any(hit)
}

fn has_block_colour(data: &Value) -> bool {
    [
        "bgColor",
        "font_color",
        "textColor",
        "rowBackgroundColor",
        "colBackgroundColor",
    ]
    .into_iter()
    .filter_map(|key| data.get(key))
    .any(is_colour)
        || any_entry(
            data,
            &[
                "row_colors",
                "column_colors",
                "row_text_colors",
                "column_text_colors",
            ],
            is_colour,
        )
}

fn set_away_from(default: &str, value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|chosen| !chosen.is_empty() && !chosen.eq_ignore_ascii_case(default))
}

fn has_text_alignment(ty: &str, data: &Value) -> bool {
    match ty {
        "simple_table" => any_entry(data, &["row_aligns", "column_aligns"], |align| {
            set_away_from("left", align)
        }),
        "paragraph" | "heading" | "bulleted_list" | "numbered_list" | "todo_list"
        | "toggle_list" | "quote" | "callout" => data
            .get("align")
            .is_some_and(|align| set_away_from("left", align)),
        _ => false,
    }
}

fn has_text_direction(data: &Value) -> bool {
    data.get("textDirection")
        .is_some_and(|direction| set_away_from("ltr", direction))
}

fn has_text(data: &Value, key: &str) -> bool {
    !data_str(data, key).trim().is_empty()
}

fn has_own_width(width: &Value) -> bool {
    const WIDTHS_WITHOUT_A_CHOICE: [f64; 2] = [150.0, 160.0];
    width
        .as_f64()
        .is_some_and(|width| !WIDTHS_WITHOUT_A_CHOICE.contains(&width))
}

fn table_losses(ty: &str, data: &Value) -> Vec<&'static str> {
    let enabled = |key: &str| data.get(key).is_some_and(py_truthy);
    let mut lost = Vec::new();
    if ty == "table" || !enabled("enable_header_row") {
        lost.push("table without a header row");
    }
    if enabled("enable_header_column") {
        lost.push("table with a header column");
    }
    if any_entry(data, &["column_widths"], has_own_width) {
        lost.push("table with its own column widths");
    }
    if any_entry(
        data,
        &["row_bold_attributes", "column_bold_attributes"],
        py_truthy,
    ) {
        lost.push("table with bold rows or columns");
    }
    lost
}

fn image_losses(data: &Value) -> Vec<&'static str> {
    if !has_text(data, "url") {
        return vec!["image without an address"];
    }
    if data_str(data, "caption").contains(']') {
        return vec!["image with a bracket in its caption"];
    }
    let sized = |key: &str| {
        data.get(key)
            .and_then(Value::as_f64)
            .is_some_and(|size| size > 0.0)
    };
    let mut lost = Vec::new();
    if sized("width") || sized("height") {
        lost.push("image size");
    }
    if data
        .get("align")
        .is_some_and(|align| set_away_from("center", align))
    {
        lost.push("image alignment");
    }
    if has_text(data, "link") {
        lost.push("image link");
    }
    lost
}

fn block_losses(ty: &str, data: &Value) -> Vec<&'static str> {
    match ty {
        "simple_table" | "table" => table_losses(ty, data),
        "image" => image_losses(data),
        _ => Vec::new(),
    }
}

fn drops_caption(ty: &str) -> bool {
    matches!(
        ty,
        "code" | "video" | "file" | "audio" | "pdf" | "google_drive" | "link_preview"
    )
}

fn table_lines(rows: &[Vec<String>]) -> Vec<String> {
    let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let Some((header, body)) = rows.split_first().filter(|_| ncols > 0) else {
        return Vec::new();
    };
    let cells: usize = rows.iter().map(Vec::len).sum();
    let pad = fits_a_grid(rows.len(), ncols, cells);
    let fmt = |cells: &[String], width: usize| {
        let padded: Vec<&str> = cells
            .iter()
            .map(String::as_str)
            .chain(std::iter::repeat(""))
            .take(width.max(cells.len()))
            .collect();
        format!("| {} |", padded.join(" | "))
    };
    let width = |cells: &[String]| if pad { ncols } else { cells.len().max(1) };
    let mut out = vec![
        fmt(header, ncols),
        format!("| {} |", vec!["---"; ncols].join(" | ")),
    ];
    out.extend(body.iter().map(|row| fmt(row, width(row))));
    out
}

fn fits_a_grid(rows: usize, columns: usize, cells: usize) -> bool {
    rows.saturating_mul(columns) <= cells.saturating_mul(8).saturating_add(256)
}

struct Renderer<'a> {
    document: &'a Document,
    names: Option<&'a Names>,
    lines: Vec<String>,
    last_blank: bool,
    seen: HashSet<&'a str>,
    losses: Losses,
    comments: HashSet<String>,
}

struct Shown<'a> {
    lines: Vec<String>,
    later: Vec<&'a String>,
    lost: Option<&'static str>,
    coloured_cells: bool,
}

impl<'a> Renderer<'a> {
    fn children_of(&self, block: &'a BlockEntry) -> &'a [String] {
        self.document
            .children_map
            .get(block.children.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn block_delta(&self, block: &'a BlockEntry) -> Cow<'a, [DeltaOp]> {
        if let Some(external_id) = block.external_id.as_deref().filter(|id| !id.is_empty()) {
            if let Some(delta) = self.document.text_map.get(external_id) {
                return Cow::Borrowed(delta.as_slice());
            }
        }
        if let Some(delta) = block.data.get("delta").filter(|delta| delta.is_array()) {
            if let Ok(delta) = Vec::<DeltaOp>::deserialize(delta) {
                return Cow::Owned(delta);
            }
        }
        Cow::Borrowed(&[])
    }

    fn is_empty_paragraph(&self, block: &'a BlockEntry) -> bool {
        if block.ty != "paragraph" {
            return false;
        }
        let external = block.external_id.as_deref().filter(|id| !id.is_empty());
        let delta = match external.and_then(|id| self.document.text_map.get(id)) {
            Some(delta) => Cow::Borrowed(delta.as_slice()),
            None => match block.data.get("delta").filter(|delta| !delta.is_null()) {
                None => Cow::Borrowed(&[][..]),
                Some(delta) => match Vec::<DeltaOp>::deserialize(delta) {
                    Ok(delta) => Cow::Owned(delta),
                    Err(_) => return false,
                },
            },
        };
        delta.iter().all(|op| op.insert.is_empty())
    }

    fn is_only_an_empty_paragraph(&self, block_ids: &[String]) -> bool {
        match block_ids {
            [only] => self.document.blocks.get(only).is_some_and(|block| {
                self.is_empty_paragraph(block) && self.children_of(block).is_empty()
            }),
            _ => false,
        }
    }

    fn record_text_losses(&mut self, delta: &[DeltaOp], style_is_lost: bool) {
        record_inline_losses(&mut self.losses, delta);
        if style_is_lost {
            self.losses.record("text style");
        }
        let ids = delta
            .iter()
            .filter_map(|op| attribute(op, "comment-ids")?.as_array())
            .flatten()
            .filter_map(Value::as_str);
        for id in ids {
            if self.comments.insert(id.to_string()) {
                self.losses.record("comment on text");
            }
        }
    }

    fn block_text(&mut self, block: &'a BlockEntry) -> String {
        let delta = self.block_delta(block);
        let segments = segments_of(&delta, self.names);
        let text = write_segments(&segments);
        self.record_text_losses(&delta, !style_comes_back(&segments, &text));
        text
    }

    fn block_plain(&self, block: &'a BlockEntry) -> String {
        self.block_delta(block)
            .iter()
            .map(|op| op.insert.as_str())
            .collect()
    }

    fn code_text(&mut self, block: &'a BlockEntry) -> String {
        const STYLES: [&str; 6] = [
            "bold",
            "italic",
            "underline",
            "strikethrough",
            "code",
            "href",
        ];
        let delta = self.block_delta(block);
        let styled = |op: &DeltaOp| {
            !op.insert.trim().is_empty() && STYLES.iter().any(|key| attribute(op, key).is_some())
        };
        self.record_text_losses(&delta, delta.iter().any(styled));
        self.block_plain(block)
    }

    fn record_block(&mut self, block: &BlockEntry, lost: Option<&'static str>, coloured: bool) {
        let (ty, data) = (block.ty.as_str(), &block.data);
        match lost {
            Some(kind) => self.losses.record(kind),
            None => {
                for kind in block_losses(ty, data) {
                    self.losses.record(kind);
                }
            }
        }
        if coloured || has_block_colour(data) {
            self.losses.record("colour");
        }
        if has_text_alignment(ty, data) {
            self.losses.record("text alignment");
        }
        if has_text_direction(data) {
            self.losses.record("text direction");
        }
        if drops_caption(ty) && has_text(data, "caption") {
            self.losses.record("caption");
        }
    }

    fn blank(&mut self, prefix: &str) {
        if self.lines.is_empty() || self.last_blank {
            return;
        }
        self.lines.push(prefix.trim_end().to_string());
        self.last_blank = true;
    }

    fn line(&mut self, prefix: &str, text: String) {
        if text.is_empty() {
            self.lines.push(prefix.trim_end().to_string());
        } else if prefix.is_empty() {
            self.lines.push(text);
        } else {
            self.lines.push(format!("{prefix}{text}"));
        }
        self.last_blank = false;
    }

    fn named_link(&self, id: &str, fallback: &str) -> String {
        link(known_name(self.names, id).unwrap_or(fallback), id)
    }

    fn own_lines(&mut self, block: &'a BlockEntry, number: u64) -> Vec<String> {
        let ty = block.ty.as_str();
        let data = &block.data;
        let mut out: Vec<String> = Vec::new();
        match ty {
            "page" | "simple_columns" | "simple_column" => {}
            "heading" => {
                let level = heading_level(data);
                out.push(marked(&"#".repeat(level), &self.block_text(block)));
            }
            "bulleted_list" => out.push(marked("-", &self.block_text(block))),
            "numbered_list" => {
                out.push(marked(&format!("{number}."), &self.block_text(block)));
            }
            "todo_list" => {
                let mark = if data.get("checked").is_some_and(py_truthy) {
                    "- [x]"
                } else {
                    "- [ ]"
                };
                out.push(marked(mark, &self.block_text(block)));
            }
            "toggle_list" => {
                let text = self.block_text(block);
                if data.get("level").is_some_and(py_truthy) {
                    out.push(marked(&"#".repeat(heading_level(data)), &text));
                } else if !text.is_empty() {
                    out.push(not_read_as_empty_paragraph(text));
                }
            }
            "quote" => out.push(marked(">", &self.block_text(block))),
            "callout" => {
                let icon = data_str(data, "icon");
                let icon = one_line(icon.trim());
                let shown = !icon.is_empty()
                    && !icon.starts_with('{')
                    && data_str(data, "icon_type") != "icon";
                let text = self.block_text(block);
                let body = match (shown, text.is_empty()) {
                    (true, true) => icon,
                    (true, false) => format!("{icon} {text}"),
                    (false, _) => text,
                };
                out.push(marked(">", &body));
            }
            "code" => {
                let language: String = data_str(data, "language")
                    .chars()
                    .filter(|ch| !ch.is_control() && *ch != '`')
                    .collect();
                let language = match language.trim() {
                    "text" => "",
                    other => other,
                };
                let body = self.code_text(block);
                let longest = body
                    .split('\n')
                    .map(|line| line.trim_start().bytes().take_while(|b| *b == b'`').count())
                    .max()
                    .unwrap_or(0);
                let fence = "`".repeat(longest.max(2) + 1);
                out.push(format!("{fence}{language}"));
                out.extend(body.split('\n').map(|line| line.replace('\r', "")));
                out.push(fence);
            }
            "divider" => out.push("***".to_string()),
            "image" => {
                let url = data_str(data, "url");
                let caption = one_line(&data_str(data, "caption"));
                if url.trim().is_empty() {
                    out.push(comment("image", "no address"));
                } else {
                    out.push(format!("![{caption}]({})", link_target(&url)));
                }
            }
            "multi_image" => {
                let urls: Vec<String> = data
                    .get("images")
                    .and_then(Value::as_array)
                    .map(|images| {
                        images
                            .iter()
                            .map(|image| data_str(image, "url"))
                            .filter(|url| !url.trim().is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                if urls.is_empty() {
                    out.push(comment("multi_image", "no images"));
                }
                out.extend(urls.iter().map(|url| format!("![]({})", link_target(url))));
            }
            "video" | "file" | "audio" | "pdf" | "google_drive" => {
                let url = data_str(data, "url");
                let name = data_str(data, "name");
                let label = if name.trim().is_empty() {
                    ty
                } else {
                    name.as_str()
                };
                if url.trim().is_empty() {
                    let note = if name.trim().is_empty() {
                        "no address".to_string()
                    } else {
                        format!("{name}, no address")
                    };
                    out.push(comment(ty, &note));
                } else {
                    out.push(link(label, &url));
                }
            }
            "link_preview" => {
                let url = data_str(data, "url");
                let name = data_str(data, "link_name");
                let label = if name.trim().is_empty() {
                    url.as_str()
                } else {
                    name.as_str()
                };
                if url.trim().is_empty() {
                    out.push(comment("link_preview", "no address"));
                } else {
                    out.push(link(label, &url));
                }
            }
            "outline" => out.push(comment("outline", "table of contents of this page")),
            "sub_page" | "linked_page" => {
                let id = data_str(data, "view_id");
                let fallback = if ty == "sub_page" {
                    "Sub-page"
                } else {
                    "Linked page"
                };
                if id.trim().is_empty() {
                    out.push(comment(ty, "no page id"));
                } else {
                    out.push(self.named_link(&id, fallback));
                }
            }
            "math_equation" => {
                let formula = match data.get("formula").filter(|v| py_truthy(v)) {
                    Some(f) => json_to_display(f),
                    None => self.block_plain(block),
                };
                out.push("$$".to_string());
                let formula = formula.trim();
                if !formula.is_empty() {
                    out.extend(formula.split('\n').map(|line| line.replace('\r', "")));
                }
                out.push("$$".to_string());
            }
            _ => {
                let label = database_label(ty);
                let text = match label {
                    Some(_) => String::new(),
                    None => self.block_text(block),
                };
                let url = data_str(data, "url");
                if let Some(label) = label {
                    let id = ["view_id", "database_id", "parent_id"]
                        .into_iter()
                        .map(|key| data_str(data, key))
                        .chain(
                            data.get("view_ids")
                                .and_then(Value::as_array)
                                .and_then(|ids| ids.first())
                                .map(json_to_display),
                        )
                        .find(|id| !id.trim().is_empty());
                    match id {
                        Some(id) => out.push(self.named_link(&id, label)),
                        None => out.push(comment(ty, "no view id")),
                    }
                } else if !text.is_empty() {
                    out.push(not_read_as_empty_paragraph(text));
                } else if ty != "paragraph"
                    && data.get("url").is_some_and(Value::is_string)
                    && !url.trim().is_empty()
                {
                    let name = data_str(data, "name");
                    let label = if name.trim().is_empty() {
                        ty
                    } else {
                        name.as_str()
                    };
                    out.push(link(label, &url));
                } else if ty != "paragraph" {
                    out.push(unsupported(ty));
                }
            }
        }
        out
    }

    fn simple_table(&mut self, block: &'a BlockEntry, depth: usize) -> Shown<'a> {
        let mut later: Vec<&'a String> = Vec::new();
        let mut lost = None;
        let mut coloured_cells = false;
        let mut rows: Vec<Vec<String>> = Vec::new();
        for row_id in self.children_of(block) {
            let row = self.document.blocks.get(row_id);
            let Some(row) = row.filter(|row| row.ty == "simple_table_row") else {
                later.push(row_id);
                continue;
            };
            if !self.seen.insert(row_id.as_str()) {
                continue;
            }
            coloured_cells |= has_block_colour(&row.data);
            let mut cells: Vec<String> = Vec::new();
            for cell_id in self.children_of(row) {
                let Some(cell) = self.document.blocks.get(cell_id) else {
                    continue;
                };
                if self.seen.insert(cell_id.as_str()) {
                    coloured_cells |= has_block_colour(&cell.data);
                    cells.push(self.cell_markdown(cell, depth + 3));
                }
            }
            rows.push(cells);
        }
        let mut out = table_lines(&rows);
        if out.is_empty() {
            out.push(comment("simple_table", "empty"));
            lost = Some("empty table");
        }
        Shown {
            lines: out,
            later,
            lost,
            coloured_cells,
        }
    }

    fn old_table(&mut self, block: &'a BlockEntry, depth: usize) -> Shown<'a> {
        let mut later: Vec<&'a String> = Vec::new();
        let mut lost = None;
        let mut coloured_cells = false;
        let mut cells: BTreeMap<(u64, u64), String> = BTreeMap::new();
        let mut unplaced = 0u64;
        for cell_id in self.children_of(block) {
            let cell = self.document.blocks.get(cell_id);
            let Some(cell) = cell.filter(|cell| cell.ty == "table/cell") else {
                later.push(cell_id);
                continue;
            };
            if !self.seen.insert(cell_id.as_str()) {
                continue;
            }
            coloured_cells |= has_block_colour(&cell.data);
            let text = self.cell_markdown(cell, depth + 2);
            let row = data_index(&cell.data, "rowPosition");
            let col = data_index(&cell.data, "colPosition");
            let place = match (row, col) {
                (Some(row), Some(col)) if !cells.contains_key(&(row, col)) => (row, col),
                _ => {
                    unplaced += 1;
                    (u64::MAX, unplaced)
                }
            };
            cells.insert(place, text);
        }
        let columns: BTreeSet<u64> = cells.keys().map(|(_, col)| *col).collect();
        let row_count = cells
            .keys()
            .map(|(row, _)| *row)
            .collect::<BTreeSet<_>>()
            .len();
        let aligned = fits_a_grid(row_count, columns.len(), cells.len());
        let column_at: HashMap<u64, usize> = columns
            .iter()
            .enumerate()
            .map(|(at, col)| (*col, at))
            .collect();
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut current: Option<u64> = None;
        for ((row, col), text) in cells {
            if current != Some(row) {
                current = Some(row);
                rows.push(if aligned {
                    vec![String::new(); columns.len()]
                } else {
                    Vec::new()
                });
            }
            let Some(cells) = rows.last_mut() else {
                continue;
            };
            match column_at.get(&col).and_then(|at| cells.get_mut(*at)) {
                Some(slot) if aligned => *slot = text,
                _ => cells.push(text),
            }
        }
        let mut out = table_lines(&rows);
        if out.is_empty() {
            out.push(unsupported(&block.ty));
            lost = Some("empty table");
        }
        Shown {
            lines: out,
            later,
            lost,
            coloured_cells,
        }
    }

    fn render(
        &mut self,
        block_ids: &'a [String],
        prefix: &str,
        depth: usize,
        in_list_item: bool,
        place: Option<&'static str>,
    ) {
        if depth > MAX_NESTING {
            if !block_ids.is_empty() {
                self.losses.record("part nested too deep");
            }
            self.blank(prefix);
            self.line(prefix, "<!-- nesting too deep -->".to_string());
            return;
        }
        let mut number = 0u64;
        let mut previous: Option<&str> = None;
        for (i, block_id) in block_ids.iter().enumerate() {
            let Some(block) = self.document.blocks.get(block_id) else {
                continue;
            };
            if !self.seen.insert(block_id.as_str()) {
                continue;
            }
            let ty = block.ty.as_str();
            let data = &block.data;
            let is_list = matches!(ty, "bulleted_list" | "numbered_list" | "todo_list");
            let tight = (in_list_item && i == 0) || (is_list && previous == Some(ty));
            previous = Some(ty);
            number = match ty {
                "numbered_list" if number == 0 => {
                    data_index(data, "number").filter(|n| *n > 0).unwrap_or(1)
                }
                "numbered_list" => number.saturating_add(1),
                _ => 0,
            };

            let mut shown = match ty {
                "simple_table" => self.simple_table(block, depth),
                "table" => self.old_table(block, depth),
                _ => Shown {
                    lines: self.own_lines(block, number),
                    later: Vec::new(),
                    lost: lost_kind(ty),
                    coloured_cells: false,
                },
            };
            if shown.lines.is_empty()
                && prints_empty_paragraph(prefix, place)
                && self.is_empty_paragraph(block)
            {
                shown.lines.push(EMPTY_PARAGRAPH_LINE.to_string());
            }

            if !shown.lines.is_empty() || shown.lost.is_some() {
                let lost = shown.lost.or(displaced_from(place, ty));
                self.record_block(block, lost, shown.coloured_cells);
            }
            if !shown.lines.is_empty() {
                if !tight {
                    self.blank(prefix);
                }
                for text in shown.lines {
                    self.line(prefix, text);
                }
            }

            for id in shown.later {
                self.render(std::slice::from_ref(id), prefix, depth + 1, false, place);
            }
            if matches!(ty, "simple_table" | "table") {
                continue;
            }
            let child_ids = self.children_of(block);
            let lines_before = self.lines.len();
            let blank_column = ty == "simple_column" && self.is_only_an_empty_paragraph(child_ids);
            if !child_ids.is_empty() && !blank_column {
                let child_prefix = match ty {
                    "quote" | "callout" => format!("{prefix}> "),
                    _ if is_list => format!("{prefix}  "),
                    _ => prefix.to_string(),
                };
                let place = place_of_children(ty, place);
                self.render(child_ids, &child_prefix, depth + 1, is_list, place);
            }
            if ty == "simple_columns" && self.lines.len() == lines_before {
                self.blank(prefix);
                self.line(prefix, comment(ty, "empty"));
            }
        }
    }

    fn cell_markdown(&mut self, cell: &'a BlockEntry, depth: usize) -> String {
        let own = self.block_text(cell);
        let outer_lines = std::mem::take(&mut self.lines);
        let outer_blank = std::mem::replace(&mut self.last_blank, false);
        self.render(self.children_of(cell), "", depth, false, Some(IN_CELL));
        let inner = std::mem::replace(&mut self.lines, outer_lines);
        self.last_blank = outer_blank;
        Some(own)
            .into_iter()
            .chain(inner)
            .filter(|line| !trim_blank(line).is_empty())
            .collect::<Vec<_>>()
            .join("<br>")
            .replace('|', "\\|")
            .trim_matches([' ', '\t', '\r'])
            .to_string()
    }
}

fn heading_level(data: &Value) -> usize {
    let raw = match data.get("level") {
        Some(v) if py_truthy(v) => v,
        _ => return 1,
    };
    let level = match raw {
        Value::Number(n) => n.as_f64().unwrap_or(1.0) as i64,
        Value::Bool(true) => 1,
        Value::String(s) => s.trim().parse::<i64>().unwrap_or(1),
        _ => 1,
    };
    level.clamp(1, 6) as usize
}

fn clean_filename(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|ch| !ch.is_control() && !crate::output::reorders_or_hides_text(*ch))
        .map(|ch| if "/\\:*?\"<>|".contains(ch) { '-' } else { ch })
        .collect();
    cleaned
        .trim_matches(|ch: char| ch == '.' || ch.is_whitespace())
        .to_string()
}

pub fn sanitize_filename(name: &str, fallback: &str) -> String {
    [name, fallback]
        .into_iter()
        .map(clean_filename)
        .find(|cleaned| !cleaned.is_empty())
        .unwrap_or_else(|| "untitled".to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::document_to_markdown;
    use crate::collab::{BlockEntry, Document};
    use crate::markdown::{parse_markdown_to_blocks, Block};

    fn entry(ty: &str, text: &str, children: &str) -> BlockEntry {
        BlockEntry {
            ty: ty.to_string(),
            data: json!({ "delta": [{ "insert": text }] }),
            children: children.to_string(),
            external_id: None,
        }
    }

    fn list_document(extra_children: Vec<(&str, BlockEntry)>) -> Document {
        let mut blocks = HashMap::from([
            ("page".to_string(), entry("page", "", "root-children")),
            (
                "item".to_string(),
                entry("bulleted_list", "item", "item-children"),
            ),
            (
                "sub".to_string(),
                entry("bulleted_list", "sub", "sub-children"),
            ),
            (
                "next".to_string(),
                entry("bulleted_list", "next", "next-children"),
            ),
        ]);
        let mut item_children = Vec::new();
        for (id, block) in extra_children {
            blocks.insert(id.to_string(), block);
            item_children.push(id.to_string());
        }
        item_children.push("sub".to_string());

        Document {
            page_id: "page".to_string(),
            blocks,
            children_map: HashMap::from([
                (
                    "root-children".to_string(),
                    vec!["item".to_string(), "next".to_string()],
                ),
                ("item-children".to_string(), item_children),
            ]),
            text_map: HashMap::new(),
        }
    }

    fn text(block: &Block) -> &str {
        block.data["delta"][0]["insert"].as_str().unwrap()
    }

    #[test]
    fn list_paragraph_and_nested_list_round_trip_with_top_level_sibling() {
        let document = list_document(vec![(
            "paragraph",
            entry("paragraph", "under item", "paragraph-children"),
        )]);

        let markdown = document_to_markdown(&document, None);
        let blocks = parse_markdown_to_blocks(&markdown, None);

        assert_eq!(blocks.len(), 2, "markdown:\n{markdown}");
        assert_eq!(blocks[0].ty, "bulleted_list");
        assert_eq!(text(&blocks[0]), "item");
        assert_eq!(blocks[0].children.len(), 2);
        assert_eq!(blocks[0].children[0].ty, "paragraph");
        assert_eq!(text(&blocks[0].children[0]), "under item");
        assert_eq!(blocks[0].children[1].ty, "bulleted_list");
        assert_eq!(text(&blocks[0].children[1]), "sub");
        assert_eq!(blocks[1].ty, "bulleted_list");
        assert_eq!(text(&blocks[1]), "next");
    }

    #[test]
    fn list_code_and_nested_list_round_trip_with_top_level_sibling() {
        let mut code = entry("code", "let x = 1;\nprintln!(\"{x}\");", "code-children");
        code.data["language"] = json!("rust");
        let document = list_document(vec![("code", code)]);

        let markdown = document_to_markdown(&document, None);
        let blocks = parse_markdown_to_blocks(&markdown, None);

        assert!(markdown.contains("  let x = 1;\n  println!(\"{x}\");\n  ```"));
        assert_eq!(blocks.len(), 2, "markdown:\n{markdown}");
        assert_eq!(blocks[0].children.len(), 2);
        assert_eq!(blocks[0].children[0].ty, "code");
        assert_eq!(blocks[0].children[0].data["language"], "rust");
        assert_eq!(
            text(&blocks[0].children[0]),
            "let x = 1;\nprintln!(\"{x}\");"
        );
        assert_eq!(blocks[0].children[1].ty, "bulleted_list");
        assert_eq!(text(&blocks[0].children[1]), "sub");
        assert_eq!(blocks[1].ty, "bulleted_list");
        assert_eq!(text(&blocks[1]), "next");
    }

    #[test]
    fn unindented_paragraph_ends_list_while_nested_lists_still_nest() {
        let blocks =
            parse_markdown_to_blocks("- item\n  under item\n  - sub\nafter list\n- next\n", None);

        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].ty, "bulleted_list");
        assert_eq!(blocks[0].children.len(), 2);
        assert_eq!(blocks[0].children[0].ty, "paragraph");
        assert_eq!(text(&blocks[0].children[0]), "under item");
        assert_eq!(blocks[0].children[1].ty, "bulleted_list");
        assert_eq!(text(&blocks[0].children[1]), "sub");
        assert_eq!(blocks[1].ty, "paragraph");
        assert_eq!(text(&blocks[1]), "after list");
        assert_eq!(blocks[2].ty, "bulleted_list");
        assert_eq!(text(&blocks[2]), "next");

        let standalone = parse_markdown_to_blocks("  standalone indent", None);
        assert_eq!(text(&standalone[0]), "  standalone indent");
    }
}
