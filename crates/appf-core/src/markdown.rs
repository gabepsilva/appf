use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::delta::DeltaOp;
use crate::mention::{mention_of_target, MENTION_CHAR};

thread_local! {
    static PROBLEMS: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

fn note_problem(problem: String) {
    PROBLEMS.with(|problems| {
        if let Some(found) = problems.borrow_mut().as_mut() {
            found.push(problem);
        }
    });
}

fn checked<T>(parse: impl FnOnce() -> T) -> Result<T, String> {
    let outer = PROBLEMS.with(|problems| problems.borrow_mut().replace(Vec::new()));
    let parsed = parse();
    let found = PROBLEMS.with(|problems| std::mem::replace(&mut *problems.borrow_mut(), outer));
    match found.unwrap_or_default().into_iter().next() {
        Some(problem) => Err(problem),
        None => Ok(parsed),
    }
}

pub fn parse_rich_text_checked(text: &str) -> Result<Vec<DeltaOp>, String> {
    checked(|| parse_rich_text(text))
}

fn heading_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(#{1,6})[ \t](.+)$").expect("HEADING_PATTERN must compile"))
}

fn ordered_list_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\d+)\.[ \t](.+)$").expect("ORDERED_LIST_PATTERN must compile"))
}

fn table_separator_cell_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^:?-+:?$").expect("TABLE_SEPARATOR_CELL_PATTERN must compile"))
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Block {
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub data: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Block>,
}

impl Block {
    pub fn new(ty: impl Into<String>, data: Value) -> Self {
        Self {
            ty: ty.into(),
            data,
            children: Vec::new(),
        }
    }

    pub fn with_children(ty: impl Into<String>, data: Value, children: Vec<Block>) -> Self {
        Self {
            ty: ty.into(),
            data,
            children,
        }
    }
}

pub fn parse_rich_text(text: &str) -> Vec<DeltaOp> {
    if text.is_empty() {
        return vec![DeltaOp::plain("")];
    }
    let events = parse_inline_events(text, &Map::new());
    let mut ops = Vec::with_capacity(events.len());
    for event in events {
        match event {
            RichEvent::Op(op) => ops.push(op),
            RichEvent::Image { alt, url } => {
                ops.push(DeltaOp::plain(format!("![{alt}]({url})")));
            }
        }
    }
    if ops.is_empty() {
        ops.push(DeltaOp::plain(""));
    }
    ops
}

fn parse_rich_blocks(text: &str, resolver: Option<&mut ImageUrlResolver<'_>>) -> Vec<Block> {
    if text.is_empty() {
        return vec![paragraph_block("")];
    }
    let mut resolver = resolver;
    let events = parse_inline_events(text, &Map::new());
    if !events.iter().any(|e| matches!(e, RichEvent::Image { .. })) {
        let ops = events
            .into_iter()
            .filter_map(|e| match e {
                RichEvent::Op(op) => Some(op),
                RichEvent::Image { .. } => None,
            })
            .collect();
        return vec![Block::new("paragraph", delta_data(ops))];
    }
    let mut blocks = Vec::new();
    let mut run: Vec<DeltaOp> = Vec::new();
    if matches!(events.first(), Some(RichEvent::Image { .. })) {
        blocks.push(paragraph_block(""));
    }
    for event in events {
        match event {
            RichEvent::Op(op) => run.push(op),
            RichEvent::Image { alt, url } => {
                let has_text = run.iter().any(|op| !op.insert.is_empty());
                if has_text {
                    blocks.push(Block::new(
                        "paragraph",
                        delta_data(std::mem::take(&mut run)),
                    ));
                } else {
                    run.clear();
                }
                let image_url = match resolver.as_deref_mut() {
                    Some(resolve) => resolve(&url, &alt),
                    None => url,
                };
                blocks.push(image_block(image_url, alt));
            }
        }
    }
    if !run.iter().all(|op| op.insert.is_empty()) {
        blocks.push(Block::new("paragraph", delta_data(run)));
    }
    blocks
}

enum RichEvent {
    Op(DeltaOp),
    Image { alt: String, url: String },
}

const NO_MATCH: usize = usize::MAX;

struct Regions {
    sealed: Vec<bool>,
    in_label: Vec<bool>,
}

fn mark(flags: &mut [bool], from: usize, to: usize) {
    flags[from..to].iter_mut().for_each(|flag| *flag = true);
}

struct InlineScan<'a> {
    text: &'a str,
    bracket: OnceCell<Vec<usize>>,
    star: OnceCell<Vec<usize>>,
    star_pair: OnceCell<Vec<usize>>,
    underscore_closes: [OnceCell<Vec<usize>>; 4],
    regions: OnceCell<Regions>,
    tilde_pair: OnceCell<Vec<usize>>,
    escaped_bracket: OnceCell<Vec<usize>>,
    paren: OnceCell<Vec<usize>>,
    path_end: OnceCell<Vec<usize>>,
    web_address_end: OnceCell<Vec<usize>>,
    scheme: OnceCell<Vec<usize>>,
    next_target: OnceCell<Vec<usize>>,
    space: OnceCell<Vec<usize>>,
    angle_close: OnceCell<Vec<usize>>,
    backtick: OnceCell<Vec<usize>>,
    underline_close: OnceCell<Vec<usize>>,
    star_counts: OnceCell<Vec<usize>>,
    dollar: OnceCell<Vec<usize>>,
    newline: OnceCell<Vec<usize>>,
}

fn touches_text_before(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_some_and(|ch| !ch.is_whitespace())
}

fn touches_text_after(text: &str, at: usize) -> bool {
    text[at..]
        .chars()
        .next()
        .is_some_and(|ch| !ch.is_whitespace())
}

fn char_before(text: &str, at: usize) -> Option<char> {
    text[..at].chars().next_back()
}

fn char_after(text: &str, at: usize) -> Option<char> {
    text.get(at..).and_then(|rest| rest.chars().next())
}

fn is_word_char(ch: Option<char>) -> bool {
    ch.is_some_and(char::is_alphanumeric)
}

fn opens_underscore_run(text: &str, at: usize, width: usize) -> bool {
    !is_word_char(char_before(text, at))
        && char_after(text, at + width).is_some_and(|ch| !ch.is_whitespace())
}

fn closes_underscore_run(text: &str, at: usize, width: usize) -> bool {
    let after = char_after(text, at + width);
    char_before(text, at).is_some_and(|ch| !ch.is_whitespace() && ch != '_')
        && !is_word_char(after)
        && (width == 2 || after != Some('_'))
}

pub(crate) fn underscore_needs_escape(text: &str, at: usize) -> bool {
    !(is_word_char(char_before(text, at)) && is_word_char(char_after(text, at + 1)))
}

fn is_spaced_star(text: &str, at: usize) -> bool {
    !touches_text_before(text, at) && !touches_text_after(text, at + 1)
}

fn star_counts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut counts = vec![0; bytes.len() + 1];
    let mut total = 0;
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\' && at + 1 < bytes.len() && is_escapable(bytes[at + 1]) {
            counts[at + 1] = total;
            counts[at + 2] = total;
            at += 2;
            continue;
        }
        if bytes[at] == b'*' && !is_spaced_star(text, at) {
            total += 1;
        }
        counts[at + 1] = total;
        at += 1;
    }
    counts
}

fn unescaped_table(bytes: &[u8], hit: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut table = vec![NO_MATCH; bytes.len() + 1];
    for at in (0..bytes.len()).rev() {
        table[at] = if bytes[at] == b'\\' && at + 1 < bytes.len() && is_escapable(bytes[at + 1]) {
            table[at + 2]
        } else if hit(at) {
            at
        } else {
            table[at + 1]
        };
    }
    table
}

fn first_table(len: usize, hit: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut table = vec![NO_MATCH; len + 1];
    for at in (0..len).rev() {
        table[at] = if hit(at) { at } else { table[at + 1] };
    }
    table
}

fn before(found: usize, end: usize) -> Option<usize> {
    (found < end).then_some(found)
}

impl<'a> InlineScan<'a> {
    fn new(text: &'a str) -> Self {
        InlineScan {
            text,
            bracket: OnceCell::new(),
            star: OnceCell::new(),
            star_pair: OnceCell::new(),
            underscore_closes: Default::default(),
            regions: OnceCell::new(),
            tilde_pair: OnceCell::new(),
            escaped_bracket: OnceCell::new(),
            paren: OnceCell::new(),
            path_end: OnceCell::new(),
            web_address_end: OnceCell::new(),
            scheme: OnceCell::new(),
            next_target: OnceCell::new(),
            space: OnceCell::new(),
            angle_close: OnceCell::new(),
            backtick: OnceCell::new(),
            underline_close: OnceCell::new(),
            star_counts: OnceCell::new(),
            dollar: OnceCell::new(),
            newline: OnceCell::new(),
        }
    }

    fn unescaped_dollar(&self, from: usize, end: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let table = self
            .dollar
            .get_or_init(|| unescaped_table(bytes, |at| bytes[at] == b'$'));
        before(table[from], end)
    }

    fn newline(&self, from: usize, end: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let table = self
            .newline
            .get_or_init(|| first_table(bytes.len(), |at| matches!(bytes[at], b'\n' | b'\r')));
        before(table[from], end)
    }

    fn unescaped_bracket(&self, from: usize, end: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let table = self
            .bracket
            .get_or_init(|| unescaped_table(bytes, |at| bytes[at] == b']'));
        before(table[from], end)
    }

    fn italic_star(&self, from: usize, end: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let table = self.star.get_or_init(|| {
            unescaped_table(bytes, |at| {
                bytes[at] == b'*' && !is_spaced_star(self.text, at)
            })
        });
        before(table[from], end)
    }

    fn unescaped_pair(&self, from: usize, end: usize, marker: u8) -> Option<usize> {
        let cell = if marker == b'*' {
            &self.star_pair
        } else {
            &self.tilde_pair
        };
        let bytes = self.text.as_bytes();
        let table =
            cell.get_or_init(|| unescaped_table(bytes, |at| bytes[at..].starts_with(&[marker; 2])));
        before(table[from], end.saturating_sub(1))
    }

    fn regions(&self) -> &Regions {
        self.regions.get_or_init(|| {
            let text = self.text;
            let bytes = text.as_bytes();
            let len = bytes.len();
            let mut regions = Regions {
                sealed: vec![false; len + 1],
                in_label: vec![false; len + 1],
            };
            let mut link_end: Option<(usize, usize)> = None;
            let mut at = 0;
            while at < len {
                if let Some((close, url_end)) = link_end.filter(|(close, _)| at >= *close) {
                    mark(&mut regions.sealed, close, url_end + 1);
                    link_end = None;
                    at = url_end + 1;
                    continue;
                }
                let inside_label = link_end.is_some();
                let next = match bytes[at] {
                    b'\\' if at + 1 < len && is_escapable(bytes[at + 1]) => at + 2,
                    b'`' => try_code(self, at, len).map_or(at + 1, |close| {
                        mark(&mut regions.sealed, at, close + 1);
                        close + 1
                    }),
                    b'$' => try_formula(self, at, len).map_or(at + 1, |close| {
                        mark(&mut regions.sealed, at, close + 1);
                        close + 1
                    }),
                    b'!' if !inside_label && bytes.get(at + 1) == Some(&b'[') => {
                        try_image(self, at, len).map_or(at + 1, |(_, url_end)| {
                            mark(&mut regions.sealed, at, url_end + 1);
                            url_end + 1
                        })
                    }
                    b'@' if !inside_label && bytes.get(at + 1) == Some(&b'[') => {
                        try_link(self, at + 1, len, Spaces::InPaths).map_or(
                            at + 1,
                            |(_, url_end)| {
                                mark(&mut regions.sealed, at, url_end + 1);
                                url_end + 1
                            },
                        )
                    }
                    b'[' if !inside_label => match try_link(self, at, len, Spaces::Nowhere) {
                        Some((close, url_end)) => {
                            mark(&mut regions.in_label, at, close + 1);
                            link_end = Some((close, url_end));
                            at + 1
                        }
                        None => at + 1,
                    },
                    _ => at + 1,
                };
                at = next;
            }
            if let Some((close, url_end)) = link_end {
                mark(&mut regions.sealed, close, url_end + 1);
            }
            regions
        })
    }

    fn underscore_close(
        &self,
        opener: usize,
        from: usize,
        end: usize,
        width: usize,
    ) -> Option<usize> {
        let regions = self.regions();
        let in_label = regions.in_label[opener];
        let slot = usize::from(width == 2) * 2 + usize::from(in_label);
        let marker: &[u8] = if width == 2 { b"__" } else { b"_" };
        let bytes = self.text.as_bytes();
        let table = self.underscore_closes[slot].get_or_init(|| {
            unescaped_table(bytes, |at| {
                bytes[at..].starts_with(marker)
                    && !regions.sealed[at]
                    && (in_label || !regions.in_label[at])
                    && closes_underscore_run(self.text, at, width)
            })
        });
        before(table[from], (end + 1).saturating_sub(width))
    }

    fn escaped_bracket(&self, from: usize, end: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let table = self
            .escaped_bracket
            .get_or_init(|| first_table(bytes.len(), |at| bytes[at..].starts_with(b"\\](")));
        before(table[from], end.saturating_sub(2))
    }

    fn paren(&self, from: usize, end: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let table = self
            .paren
            .get_or_init(|| first_table(bytes.len(), |at| bytes[at] == b')'));
        before(table[from], end)
    }

    fn first_of(
        &self,
        table: &OnceCell<Vec<usize>>,
        hit: impl Fn(&[u8]) -> bool,
        from: usize,
        end: usize,
    ) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let table = table.get_or_init(|| first_table(bytes.len(), |at| hit(&bytes[at..])));
        before(table[from], end)
    }

    fn reaches_next_target(&self, from: usize, end: usize) -> bool {
        self.first_of(&self.next_target, |rest| rest.starts_with(b"]("), from, end)
            .is_some()
    }

    fn balanced_address_end(&self, from: usize, end: usize, spaces: Spaces) -> Option<usize> {
        let first_close = self.paren(from, end)?;
        let is_web = self
            .first_of(
                &self.scheme,
                |rest| rest.starts_with(SCHEME_MARK.as_bytes()),
                from,
                first_close,
            )
            .is_some();
        let table = if is_web {
            &self.web_address_end
        } else {
            &self.path_end
        };
        let table = table.get_or_init(|| balanced_paren_table(self.text.as_bytes(), is_web));
        let url_end = before(table[from], end)?;
        let has_space = self
            .first_of(
                &self.space,
                |rest| rest[0].is_ascii_whitespace(),
                from,
                url_end,
            )
            .is_some();
        let spaces_belong = spaces == Spaces::InPaths && !is_web;
        (!self.reaches_next_target(from, url_end) && (!has_space || spaces_belong))
            .then_some(url_end)
    }

    fn angle_address_end(&self, from: usize, end: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        if bytes.get(from) != Some(&b'<') {
            return None;
        }
        let table = self
            .angle_close
            .get_or_init(|| first_table(bytes.len(), |at| bytes[at..].starts_with(b">)")));
        let url_end = before(table[from], end.saturating_sub(1))? + 1;
        if self.reaches_next_target(from, url_end) {
            return None;
        }
        in_angle_brackets(&self.text[from..url_end]).map(|_| url_end)
    }

    fn backtick(&self, from: usize, end: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let table = self
            .backtick
            .get_or_init(|| first_table(bytes.len(), |at| bytes[at] == b'`'));
        before(table[from], end)
    }

    fn underline_close(&self, from: usize, end: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let table = self
            .underline_close
            .get_or_init(|| first_table(bytes.len(), |at| bytes[at..].starts_with(b"</u>")));
        before(table[from], end.saturating_sub(3))
    }

    fn stars_between(&self, from: usize, to: usize) -> usize {
        let counts = self.star_counts.get_or_init(|| star_counts(self.text));
        counts[to] - counts[from]
    }
}

fn parse_inline_events(text: &str, extra: &Map<String, Value>) -> Vec<RichEvent> {
    parse_inline_range(&InlineScan::new(text), 0, text.len(), extra)
}

fn parse_inline_range(
    scan: &InlineScan<'_>,
    from: usize,
    end: usize,
    extra: &Map<String, Value>,
) -> Vec<RichEvent> {
    let mut events: Vec<RichEvent> = Vec::new();
    let mut plain = String::new();
    let text = scan.text;
    let bytes = &text.as_bytes()[..end];
    let mut i = from;
    let mut unclosed_runs = HashSet::new();

    let flush = |events: &mut Vec<RichEvent>, plain: &mut String| {
        if !plain.is_empty() {
            let text = std::mem::take(plain);
            events.push(if extra.is_empty() {
                RichEvent::Op(DeltaOp::plain(text))
            } else {
                RichEvent::Op(DeltaOp::with_attributes(text, extra.clone()))
            });
        }
    };
    let push_op = |events: &mut Vec<RichEvent>, insert: &str, key: &str, value: Value| {
        let mut attrs = extra.clone();
        attrs.insert(key.to_string(), value);
        events.push(if attrs.is_empty() {
            RichEvent::Op(DeltaOp::plain(insert))
        } else {
            RichEvent::Op(DeltaOp::with_attributes(insert, attrs))
        });
    };

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() && is_escapable(bytes[i + 1]) {
            plain.push(bytes[i + 1] as char);
            i += 2;
            continue;
        }
        if b == b'\\' && bytes.get(i + 1) == Some(&b'\n') {
            plain.push('\n');
            i += 2;
            continue;
        }
        match b {
            b'`' => match try_code(scan, i, end) {
                Some(close) => {
                    flush(&mut events, &mut plain);
                    push_op(&mut events, &text[i + 1..close], "code", json!(true));
                    i = close + 1;
                }
                None => {
                    plain.push('`');
                    i += 1;
                }
            },
            b'!' if bytes.get(i + 1) == Some(&b'[') => match try_image(scan, i, end) {
                Some((close, url_end)) => {
                    flush(&mut events, &mut plain);
                    events.push(RichEvent::Image {
                        alt: text[i + 2..close].to_string(),
                        url: address_in(&text[close + 2..url_end]).into_owned(),
                    });
                    i = url_end + 1;
                }
                None => {
                    plain.push('!');
                    i += 1;
                }
            },
            b'[' => match try_link(scan, i, end, Spaces::Nowhere) {
                Some((close, url_end)) => {
                    flush(&mut events, &mut plain);
                    let mut attrs = extra.clone();
                    attrs.insert(
                        "href".to_string(),
                        json!(address_in(&text[close + 2..url_end])),
                    );
                    let nested = parse_inline_range(scan, i + 1, close, &attrs);
                    events.extend(nested);
                    i = url_end + 1;
                }
                None => {
                    plain.push('[');
                    i += 1;
                }
            },
            b'@' if bytes.get(i + 1) == Some(&b'[') => {
                match try_link(scan, i + 1, end, Spaces::InPaths) {
                    Some((close, url_end)) => {
                        let label = &text[i + 2..close];
                        match mention_of_target(&address_in(&text[close + 2..url_end]), label) {
                            Ok(mention) => {
                                flush(&mut events, &mut plain);
                                push_op(&mut events, MENTION_CHAR, "mention", mention);
                            }
                            Err(problem) => {
                                note_problem(problem);
                                plain.push_str(&text[i..=url_end]);
                            }
                        }
                        i = url_end + 1;
                    }
                    None => {
                        plain.push('@');
                        i += 1;
                    }
                }
            }
            b'$' => match try_formula(scan, i, end) {
                Some(close) => {
                    flush(&mut events, &mut plain);
                    push_op(&mut events, "$", "formula", json!(&text[i + 1..close]));
                    i = close + 1;
                }
                None => {
                    plain.push('$');
                    i += 1;
                }
            },
            b'*' => {
                let bold = try_pair(scan, i, end, b'*').map(|close| (close, 2, "bold"));
                let found = bold.or_else(|| {
                    try_italic(scan, i, end, &mut unclosed_runs).map(|close| (close, 1, "italic"))
                });
                match found {
                    Some((close, width, key)) => {
                        flush(&mut events, &mut plain);
                        let mut attrs = extra.clone();
                        attrs.insert(key.to_string(), json!(true));
                        let nested = parse_inline_range(scan, i + width, close, &attrs);
                        events.extend(nested);
                        i = close + width;
                    }
                    None => {
                        plain.push('*');
                        i += 1;
                    }
                }
            }
            b'_' => {
                let found = try_double_underscore(scan, i, end)
                    .map(|(close, both)| {
                        let marks: &[&str] = if both { &["bold", "italic"] } else { &["bold"] };
                        (i + marks.len() + 1, close, close + marks.len() + 1, marks)
                    })
                    .or_else(|| {
                        try_single_underscore(scan, i, end)
                            .map(|close| (i + 1, close, close + 1, &["italic"][..]))
                    });
                match found {
                    Some((content_start, content_end, next, marks)) => {
                        flush(&mut events, &mut plain);
                        let mut attrs = extra.clone();
                        for key in marks {
                            attrs.insert((*key).to_string(), json!(true));
                        }
                        let nested = parse_inline_range(scan, content_start, content_end, &attrs);
                        events.extend(nested);
                        i = next;
                    }
                    None => {
                        plain.push('_');
                        i += 1;
                    }
                }
            }
            b'~' if bytes.get(i + 1) == Some(&b'~') => match try_pair(scan, i, end, b'~') {
                Some(close) => {
                    flush(&mut events, &mut plain);
                    let mut attrs = extra.clone();
                    attrs.insert("strikethrough".to_string(), json!(true));
                    let nested = parse_inline_range(scan, i + 2, close, &attrs);
                    events.extend(nested);
                    i = close + 2;
                }
                None => {
                    plain.push('~');
                    i += 1;
                }
            },
            b'<' => {
                let rest = &bytes[i..];
                let underline = rest
                    .starts_with(b"<u>")
                    .then(|| scan.underline_close(i + 3, end))
                    .flatten()
                    .filter(|close| *close > i + 3);
                if let Some(close) = underline {
                    flush(&mut events, &mut plain);
                    let mut attrs = extra.clone();
                    attrs.insert("underline".to_string(), json!(true));
                    let nested = parse_inline_range(scan, i + 3, close, &attrs);
                    events.extend(nested);
                    i = close + 4;
                } else if let Some(tag) = line_break_tag(rest) {
                    plain.push('\n');
                    i += tag;
                } else {
                    plain.push('<');
                    i += 1;
                }
            }
            _ => {
                let run_end = bytes[i + 1..]
                    .iter()
                    .position(|b| starts_inline_markup(*b))
                    .map_or(end, |at| i + 1 + at);
                plain.push_str(&text[i..run_end]);
                i = run_end;
            }
        }
    }
    flush(&mut events, &mut plain);
    events
}

fn starts_inline_markup(b: u8) -> bool {
    matches!(
        b,
        b'\\' | b'`' | b'!' | b'[' | b'*' | b'_' | b'~' | b'<' | b'@' | b'$'
    )
}

pub(crate) fn has_no_inline_markup(text: &str) -> bool {
    !text.bytes().any(starts_inline_markup)
}

fn is_escapable(b: u8) -> bool {
    matches!(
        b,
        b'\\'
            | b'`'
            | b'*'
            | b'_'
            | b'['
            | b']'
            | b'~'
            | b'#'
            | b'-'
            | b'+'
            | b'>'
            | b'.'
            | b'$'
            | b'<'
            | b'@'
            | b'&'
    )
}

fn line_break_tag(rest: &[u8]) -> Option<usize> {
    [&b"<br>"[..], b"<br/>", b"<br />"]
        .into_iter()
        .find(|tag| rest.starts_with(tag))
        .map(<[u8]>::len)
}

fn try_formula(scan: &InlineScan<'_>, start: usize, end: usize) -> Option<usize> {
    let text = scan.text;
    let after_dollar = text[..start].ends_with('$');
    let opens = !after_dollar
        && text[start + 1..end]
            .chars()
            .next()
            .is_some_and(|ch| !ch.is_whitespace() && ch != '$');
    if !opens {
        return None;
    }
    let close = scan.unescaped_dollar(start + 1, end)?;
    let closes = touches_text_before(text, close)
        && !text[close + 1..end]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_digit());
    let one_line = scan.newline(start + 1, close).is_none();
    (closes && one_line).then_some(close)
}

fn try_code(scan: &InlineScan<'_>, start: usize, end: usize) -> Option<usize> {
    scan.backtick(start + 1, end)
        .filter(|close| *close > start + 1)
}

const SCHEME_MARK: &str = "://";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spaces {
    InPaths,
    Nowhere,
}

fn url_end_after(scan: &InlineScan<'_>, close: usize, end: usize, spaces: Spaces) -> Option<usize> {
    let url_start = close + 2;
    scan.angle_address_end(url_start, end)
        .or_else(|| scan.balanced_address_end(url_start, end, spaces))
        .or_else(|| scan.paren(url_start, end))
        .filter(|url_end| *url_end != url_start)
}

fn is_escaped_paren(bytes: &[u8], at: usize) -> bool {
    bytes[at] == b'\\' && matches!(bytes.get(at + 1), Some(b'(' | b')'))
}

fn balanced_paren_table(bytes: &[u8], with_escapes: bool) -> Vec<usize> {
    let mut table = vec![NO_MATCH; bytes.len() + 1];
    for at in (0..bytes.len()).rev() {
        table[at] = match bytes[at] {
            b'\n' => NO_MATCH,
            b')' => at,
            b'(' => match table[at + 1] {
                NO_MATCH => NO_MATCH,
                inner => table[inner + 1],
            },
            _ if with_escapes && is_escaped_paren(bytes, at) => table[at + 2],
            _ => table[at + 1],
        };
    }
    table
}

fn in_angle_brackets(raw: &str) -> Option<&str> {
    raw.strip_prefix('<')?
        .strip_suffix('>')
        .filter(|address| !address.is_empty() && !address.contains(['<', '>', '\n']))
}

fn address_in(raw: &str) -> Cow<'_, str> {
    if let Some(address) = in_angle_brackets(raw) {
        return Cow::Borrowed(address);
    }
    if raw.contains(SCHEME_MARK) && (raw.contains("\\(") || raw.contains("\\)")) {
        return Cow::Owned(raw.replace("\\(", "(").replace("\\)", ")"));
    }
    Cow::Borrowed(raw)
}

fn try_link(
    scan: &InlineScan<'_>,
    start: usize,
    end: usize,
    spaces: Spaces,
) -> Option<(usize, usize)> {
    let bytes = &scan.text.as_bytes()[..end];
    let close = match scan.unescaped_bracket(start + 1, end) {
        Some(close) if bytes.get(close + 1) == Some(&b'(') => close,
        Some(_) => return None,
        None => scan.escaped_bracket(start + 1, end)?,
    };
    if close == start + 1 {
        return None;
    }
    Some((close, url_end_after(scan, close, end, spaces)?))
}

fn try_image(scan: &InlineScan<'_>, start: usize, end: usize) -> Option<(usize, usize)> {
    let bytes = &scan.text.as_bytes()[..end];
    debug_assert!(bytes[start] == b'!' && bytes.get(start + 1) == Some(&b'['));
    let close = scan.unescaped_bracket(start + 2, end)?;
    if bytes.get(close + 1) != Some(&b'(') {
        return None;
    }
    Some((close, url_end_after(scan, close, end, Spaces::InPaths)?))
}

fn try_pair(scan: &InlineScan<'_>, start: usize, end: usize, marker: u8) -> Option<usize> {
    let bytes = &scan.text.as_bytes()[..end];
    if bytes.get(start + 1) != Some(&marker) {
        return None;
    }
    let content_start = start + 2;
    let first = *bytes.get(content_start)?;
    let bold = marker == b'*';
    if first == marker && (!bold || bytes.get(content_start + 1) == Some(&marker)) {
        return None;
    }
    let escaped = first == b'\\'
        && bytes
            .get(content_start + 1)
            .is_some_and(|b| is_escapable(*b));
    let search_from = content_start + if escaped { 2 } else { 1 };
    let close = scan.unescaped_pair(search_from, end, marker)?;
    if !bold {
        return Some(close);
    }
    let stars = scan.stars_between(content_start, close);
    let third = bytes.get(close + 2) == Some(&b'*');
    if first == marker && stars < 2 && !third {
        return None;
    }
    Some(if third && stars % 2 == 1 {
        close + 1
    } else {
        close
    })
}

fn try_double_underscore(scan: &InlineScan<'_>, start: usize, end: usize) -> Option<(usize, bool)> {
    let text = scan.text;
    let bytes = &text.as_bytes()[..end];
    if bytes.get(start + 1) != Some(&b'_') || !opens_underscore_run(text, start, 2) {
        return None;
    }
    let content_start = start + 2;
    let close = scan.underscore_close(start, content_start + 1, end, 2)?;
    let both = bytes[content_start] == b'_'
        && bytes.get(close + 2) == Some(&b'_')
        && close > content_start + 1;
    Some((close, both))
}

fn try_single_underscore(scan: &InlineScan<'_>, start: usize, end: usize) -> Option<usize> {
    let text = scan.text;
    if text.as_bytes().get(start + 1) == Some(&b'_') || !opens_underscore_run(text, start, 1) {
        return None;
    }
    scan.underscore_close(start, start + 2, end, 1)
}

fn star_run(bytes: &[u8], start: usize) -> usize {
    bytes[start..].iter().take_while(|b| **b == b'*').count()
}

fn try_italic(
    scan: &InlineScan<'_>,
    start: usize,
    end: usize,
    unclosed_runs: &mut HashSet<(usize, bool)>,
) -> Option<usize> {
    let text = &scan.text[..end];
    let bytes = text.as_bytes();
    let content_start = start + 1;
    let mut search_from = match &bytes[content_start..] {
        [b'*', b'*', b'*', ..] => return None,
        [b'*', b'*', ..] => try_pair(scan, content_start, end, b'*')? + 2,
        [b'*', ..] => return None,
        _ if is_spaced_star(scan.text, start) => return None,
        _ => content_start,
    };
    let starts_with_bold = search_from != content_start;
    let mut passed = Vec::new();
    while let Some(run) = scan
        .italic_star(search_from, end)
        .filter(|run| !unclosed_runs.contains(&(*run, starts_with_bold)))
    {
        passed.push((run, starts_with_bold));
        let after = run + star_run(bytes, run);
        let closes = touches_text_before(text, run);
        let opens = touches_text_after(text, after);
        let width = after - run;
        let lone_star_closes = width == 1 && (closes || !starts_with_bold);
        if lone_star_closes || (closes && (!opens || width > 2)) {
            return Some(run);
        }
        search_from = match try_pair(scan, run, end, b'*') {
            Some(close) => close + 2,
            None if width == 1 || (opens && !closes) => break,
            None => after,
        };
    }
    unclosed_runs.extend(passed);
    None
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    let mut object = Map::new();
    for (key, value) in entries {
        object.insert(key.to_string(), value);
    }
    Value::Object(object)
}

fn delta_data(ops: Vec<DeltaOp>) -> Value {
    let mut delta = Vec::with_capacity(ops.len());
    delta.extend(ops.into_iter().map(DeltaOp::into_value));
    object([("delta", Value::Array(delta))])
}

fn rich_block(
    ty: &str,
    mut data: Value,
    text: &str,
    resolver: Option<&mut ImageUrlResolver<'_>>,
) -> Block {
    let mut run = parse_rich_blocks(text, resolver);
    let after_head = if run.is_empty() {
        Vec::new()
    } else {
        run.split_off(1)
    };
    let delta = match run.pop().map(|head| head.data) {
        Some(Value::Object(mut head_data)) => head_data.remove("delta"),
        _ => None,
    };
    data["delta"] = delta.unwrap_or_else(|| json!([]));
    Block::with_children(ty, data, after_head)
}

fn code_block(language: &str, mut text: String) -> Block {
    text.shrink_to_fit();
    let mut data = delta_data(vec![DeltaOp::plain(text)]);
    data["language"] = json!(if language.is_empty() {
        "text"
    } else {
        language
    });
    Block::new("code", data)
}

pub fn heading_block(level: usize, text: &str) -> Block {
    Block::new(
        "heading",
        json!({ "level": level, "delta": parse_rich_text(text) }),
    )
}

pub fn paragraph_block(text: &str) -> Block {
    Block::new("paragraph", delta_data(parse_rich_text(text)))
}

pub fn image_block(url: impl Into<String>, caption: impl Into<String>) -> Block {
    let caption = caption.into();
    let mut data = object([("url", Value::String(url.into()))]);
    if !caption.is_empty() {
        data["caption"] = Value::String(caption);
    }
    Block::new("image", data)
}

pub fn math_block(formula: impl Into<String>) -> Block {
    let formula = Value::String(formula.into());
    Block::new("math_equation", object([("formula", formula)]))
}

pub fn table_block(header: &str, body: &[String]) -> Block {
    let ncols = split_table_row(header).len();
    let mut column_widths = Map::new();
    for col in 0..ncols {
        column_widths.insert(col.to_string(), json!(150));
    }
    let mut rows = vec![table_row_block(header, ncols)];
    for row in body {
        rows.push(table_row_block(row, ncols));
    }
    Block::with_children(
        "simple_table",
        object([
            ("enable_header_row", json!(true)),
            ("enable_header_column", json!(false)),
            ("column_widths", Value::Object(column_widths)),
        ]),
        rows,
    )
}

pub fn table_row_block(row: &str, ncols: usize) -> Block {
    let mut cells = split_table_row(row);
    cells.resize(ncols, String::new());
    Block::with_children(
        "simple_table_row",
        json!({}),
        cells.iter().map(|c| table_cell_block(c)).collect(),
    )
}

pub fn table_cell_block(text: &str) -> Block {
    Block::with_children("simple_table_cell", json!({}), cell_blocks(text))
}

fn cell_blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph: Option<(usize, usize)> = None;
    for (start, end) in line_break_spans(text) {
        match list_item_of(without_indent(&text[start..end])).filter(holds_more_than_a_marker) {
            Some(item) => {
                if let Some((from, to)) = paragraph.take() {
                    blocks.push(paragraph_block(&text[from..to]));
                }
                let mut data = item.data;
                data["delta"] = delta_data(parse_rich_text(item.text))["delta"].take();
                blocks.push(Block::new(item.ty, data));
            }
            None => {
                let from = paragraph.map_or(start, |(from, _)| from);
                paragraph = Some((from, end));
            }
        }
    }
    if let Some((from, to)) = paragraph {
        blocks.push(paragraph_block(&text[from..to]));
    }
    blocks
}

fn holds_more_than_a_marker(item: &ListItem<'_>) -> bool {
    item.ty == "todo_list" || !item.text.is_empty()
}

fn line_break_spans(text: &str) -> Vec<(usize, usize)> {
    let scan = InlineScan::new(text);
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\' && bytes.get(at + 1).copied().is_some_and(is_escapable) {
            at += 2;
            continue;
        }
        let tag = (bytes[at] == b'<')
            .then(|| line_break_tag(&bytes[at..]))
            .flatten()
            .filter(|_| {
                let regions = scan.regions();
                !regions.sealed[at] && !regions.in_label[at]
            });
        match tag {
            Some(tag) => {
                spans.push((start, at));
                at += tag;
                start = at;
            }
            None => at += 1,
        }
    }
    spans.push((start, bytes.len()));
    spans
}

fn split_on_unescaped_pipes(row: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut prev: Option<char> = None;
    for ch in row.chars() {
        if ch == '|' && prev != Some('\\') {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
        prev = Some(ch);
    }
    parts.push(current);
    parts
}

fn split_table_row(row: &str) -> Vec<String> {
    let mut row = trim_blank(row);
    if let Some(rest) = row.strip_prefix('|') {
        row = rest;
    }
    if let Some(rest) = row.strip_suffix('|') {
        row = rest;
    }
    split_on_unescaped_pipes(row)
        .into_iter()
        .map(|part| trim_blank(&part).replace("\\|", "|"))
        .collect()
}

fn is_table_separator(line: &str) -> bool {
    let stripped = trim_blank(line);
    if !stripped.contains('|') {
        return false;
    }
    let cells = split_table_row(stripped);
    if cells.is_empty() {
        return false;
    }
    cells
        .iter()
        .all(|cell| table_separator_cell_pattern().is_match(cell))
}

fn strip_front_matter(lines: &mut Vec<&str>) {
    if lines.first().map(|l| l.trim()) != Some("---") {
        return;
    }
    for idx in 1..lines.len() {
        let line = lines[idx].trim();
        if line == "---" {
            let is_front_matter = lines[1..idx].iter().all(|l| looks_like_yaml(l.trim()));
            if is_front_matter {
                lines.drain(..=idx);
            }
            return;
        }
    }
}

fn looks_like_yaml(line: &str) -> bool {
    if line.is_empty() || line.starts_with('#') {
        return true;
    }
    match line.find(':') {
        Some(colon) => {
            let key = &line[..colon];
            !key.is_empty()
                && !key.starts_with(' ')
                && (colon + 1 == line.len() || line.as_bytes().get(colon + 1) == Some(&b' '))
        }
        None => false,
    }
}

pub const EMPTY_PARAGRAPH_LINE: &str = "&nbsp;";

pub fn is_blank_text(text: &str) -> bool {
    text.chars()
        .all(|ch| matches!(ch, ' ' | '\t' | '\r' | '\n'))
}

pub(crate) fn trim_blank(text: &str) -> &str {
    text.trim_matches([' ', '\t', '\r'])
}

fn without_indent(line: &str) -> &str {
    line.trim_start_matches([' ', '\t'])
}

fn todo_item(lead: &str) -> Option<(bool, &str)> {
    let rest = lead.strip_prefix("- [")?;
    let (checked, rest) = match rest.as_bytes().first()? {
        b' ' => (false, rest.get(1..)?),
        b'x' | b'X' => (true, rest.get(1..)?),
        _ => return None,
    };
    let rest = rest.strip_prefix(']')?;
    match rest.strip_prefix(' ') {
        Some(text) => Some((checked, text)),
        None => trim_blank(rest).is_empty().then_some((checked, "")),
    }
}

struct ListItem<'a> {
    ty: &'static str,
    data: Value,
    text: &'a str,
}

fn list_item_of(lead: &str) -> Option<ListItem<'_>> {
    list_item_with_marker(lead).map(|item| ListItem {
        text: text_or_nothing(item.text),
        ..item
    })
}

fn list_item_with_marker(lead: &str) -> Option<ListItem<'_>> {
    let bare = trim_blank(lead);
    if let Some((checked, text)) = todo_item(lead) {
        let data = json!({ "checked": checked });
        return Some(ListItem {
            ty: "todo_list",
            data,
            text,
        });
    }
    let bullet = ["-", "*", "+"].into_iter().any(|mark| {
        lead.strip_prefix(mark)
            .is_some_and(|rest| rest.starts_with(' '))
    });
    if bare == "-" || bare == "+" || bullet {
        let text = if bullet { &lead[2..] } else { "" };
        return Some(ListItem {
            ty: "bulleted_list",
            data: json!({}),
            text,
        });
    }
    let ordered_line = if lead.starts_with(char::is_numeric) {
        ordered_list_pattern().captures(lead)
    } else {
        None
    };
    let (digits, text) = match ordered_line {
        Some(ordered) => (
            ordered.get(1).map_or("", |m| m.as_str()),
            ordered.get(2).map_or("", |m| m.as_str()),
        ),
        None if empty_ordered_item(bare) => (bare.trim_end_matches('.'), ""),
        None => return None,
    };
    let data = json!({ "number": list_start_number(digits) });
    Some(ListItem {
        ty: "numbered_list",
        data,
        text,
    })
}

fn text_or_nothing(text: &str) -> &str {
    if trim_blank(text).is_empty() {
        ""
    } else {
        text
    }
}

fn heading_of(lead: &str) -> Option<(usize, &str)> {
    if !lead.starts_with('#') {
        return None;
    }
    if let Some(heading) = heading_pattern().captures(lead) {
        return Some((
            heading.get(1).map_or(0, |m| m.as_str().len()),
            heading.get(2).map_or("", |m| text_or_nothing(m.as_str())),
        ));
    }
    let bare = trim_blank(lead);
    (bare.len() <= 6 && bare.bytes().all(|b| b == b'#')).then_some((bare.len(), ""))
}

fn quote_text_of(lead: &str) -> Option<&str> {
    match lead.strip_prefix("> ") {
        Some(text) => Some(text),
        None if trim_blank(lead) == ">" => Some(""),
        None => None,
    }
}

struct ImageLine<'a> {
    alt: &'a str,
    url: Cow<'a, str>,
}

fn image_line(bare: &str) -> Option<ImageLine<'_>> {
    if !bare.starts_with("![") {
        return None;
    }
    let close = bare.find(']')?;
    if !bare[close + 1..].starts_with('(') {
        return None;
    }
    let scan = InlineScan::new(bare);
    let url_end = url_end_after(&scan, close, bare.len(), Spaces::InPaths)?;
    (url_end + 1 == bare.len()).then(|| ImageLine {
        alt: &bare[2..close],
        url: address_in(&bare[close + 2..url_end]),
    })
}

fn one_line_formula(bare: &str) -> Option<&str> {
    bare.strip_prefix("$$")
        .and_then(|rest| rest.strip_suffix("$$"))
        .filter(|formula| !formula.is_empty())
}

#[derive(Debug, Clone, Copy)]
struct Fence<'a> {
    mark: u8,
    width: usize,
    info: &'a str,
}

fn fence_of(bare: &str) -> Option<Fence<'_>> {
    let mark = *bare.as_bytes().first()?;
    if !matches!(mark, b'`' | b'~') {
        return None;
    }
    let width = bare.bytes().take_while(|b| *b == mark).count();
    (width >= 3).then(|| Fence {
        mark,
        width,
        info: bare[width..].trim(),
    })
}

impl Fence<'_> {
    fn closes(&self, open: &Fence<'_>) -> bool {
        self.mark == open.mark
            && self.width >= open.width
            && (self.mark == b'`' || self.info.is_empty())
    }
}

struct OpenCode<'a> {
    fence: Fence<'a>,
    indent: &'a str,
    level: usize,
    text: Option<String>,
}

impl OpenCode<'_> {
    fn add_line(&mut self, line: &str) {
        let line = line.strip_prefix(self.indent).unwrap_or(line);
        match &mut self.text {
            Some(text) => {
                text.push('\n');
                text.push_str(line);
            }
            None => self.text = Some(line.to_string()),
        }
    }

    fn into_block(self) -> Block {
        code_block(self.fence.info, self.text.unwrap_or_default())
    }
}

fn is_divider_line(bare: &str) -> bool {
    matches!(bare, "---" | "***" | "___")
}

fn starts_own_block(lines: &[&str], at: usize) -> bool {
    let lead = without_indent(lines[at]);
    let bare = trim_blank(lead);
    bare.is_empty()
        || bare == EMPTY_PARAGRAPH_LINE
        || fence_of(bare).is_some()
        || is_divider_line(bare)
        || (bare.starts_with('|')
            && lines
                .get(at + 1)
                .is_some_and(|next| is_table_separator(next)))
        || bare == "$$"
        || one_line_formula(bare).is_some()
        || image_line(bare).is_some()
        || heading_of(lead).is_some()
        || list_item_of(lead).is_some()
        || quote_text_of(lead).is_some()
}

fn empty_ordered_item(stripped: &str) -> bool {
    stripped.strip_suffix('.').is_some_and(|digits| {
        (1..=9).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

fn list_indent_level(line: &str) -> usize {
    let mut width = 0usize;
    for ch in line.chars() {
        match ch {
            '\t' => width += 2,
            ' ' => width += 1,
            _ => break,
        }
    }
    width / 2
}

fn block_at_path_mut<'a>(blocks: &'a mut [Block], path: &[usize]) -> &'a mut Block {
    let mut current = &mut blocks[path[0]];
    for &idx in &path[1..] {
        current = &mut current.children[idx];
    }
    current
}

pub type ImageUrlResolver<'a> = dyn FnMut(&str, &str) -> String + 'a;

pub fn parse_markdown_to_blocks(
    content: &str,
    image_url_resolver: Option<&mut ImageUrlResolver<'_>>,
) -> Vec<Block> {
    let mut resolver = image_url_resolver;
    let mut blocks: Vec<Block> = Vec::new();
    let mut open_code: Option<OpenCode<'_>> = None;

    let mut list_stack: Vec<(usize, Vec<usize>)> = Vec::new();

    fn push_list_item(
        blocks: &mut Vec<Block>,
        list_stack: &mut Vec<(usize, Vec<usize>)>,
        level: usize,
        block: Block,
    ) {
        while matches!(list_stack.last(), Some(&(top, _)) if top >= level) {
            list_stack.pop();
        }
        let path = match list_stack.last() {
            Some((_, parent_path)) => {
                let parent = block_at_path_mut(blocks, parent_path);
                parent.children.push(block);
                let mut path = parent_path.clone();
                path.push(parent.children.len() - 1);
                path
            }
            None => {
                blocks.push(block);
                vec![blocks.len() - 1]
            }
        };
        list_stack.push((level, path));
    }

    fn push_non_list_block(
        blocks: &mut Vec<Block>,
        list_stack: &mut Vec<(usize, Vec<usize>)>,
        level: usize,
        block: Block,
    ) {
        while matches!(list_stack.last(), Some(&(top, _)) if top >= level) {
            list_stack.pop();
        }
        match list_stack.last() {
            Some((_, parent_path)) => {
                block_at_path_mut(blocks, parent_path).children.push(block);
            }
            None => blocks.push(block),
        }
    }

    let mut lines: Vec<&str> = content.lines().collect();
    strip_front_matter(&mut lines);
    let total = lines.len();
    let mut i = 0usize;

    while i < total {
        let line = lines[i];
        let lead = without_indent(line);
        let stripped = trim_blank(lead);

        let fence = fence_of(stripped);
        if let Some(mut code) = open_code.take() {
            if fence.is_some_and(|fence| fence.closes(&code.fence)) {
                let level = code.level;
                push_non_list_block(&mut blocks, &mut list_stack, level, code.into_block());
            } else {
                code.add_line(line);
                open_code = Some(code);
            }
            i += 1;
            continue;
        }
        if let Some(fence) = fence {
            open_code = Some(OpenCode {
                fence,
                indent: &line[..line.len() - lead.len()],
                level: list_indent_level(line),
                text: None,
            });
            i += 1;
            continue;
        }

        if stripped.is_empty() {
            i += 1;
            continue;
        }

        if stripped == EMPTY_PARAGRAPH_LINE {
            let level = list_indent_level(line);
            let block = rich_block("paragraph", json!({}), "", resolver.as_deref_mut());
            push_non_list_block(&mut blocks, &mut list_stack, level, block);
            i += 1;
            continue;
        }

        if is_divider_line(stripped) {
            let level = list_indent_level(line);
            push_non_list_block(
                &mut blocks,
                &mut list_stack,
                level,
                Block::new("divider", json!({})),
            );
            i += 1;
            continue;
        }

        if stripped.starts_with('|') && i + 1 < total && is_table_separator(lines[i + 1]) {
            let header = lines[i];
            let mut body: Vec<String> = Vec::new();
            let mut j = i + 2;
            while j < total && trim_blank(lines[j]).starts_with('|') {
                body.push(lines[j].to_string());
                j += 1;
            }
            let level = list_indent_level(line);
            push_non_list_block(
                &mut blocks,
                &mut list_stack,
                level,
                table_block(header, &body),
            );
            i = j;
            continue;
        }

        if stripped == "$$" {
            let level = list_indent_level(line);
            let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
            let mut formula = String::new();
            let mut j = i + 1;
            while j < total && trim_blank(lines[j]) != "$$" {
                if j > i + 1 {
                    formula.push('\n');
                }
                formula.push_str(lines[j].strip_prefix(indent).unwrap_or(lines[j]));
                j += 1;
            }
            formula.shrink_to_fit();
            push_non_list_block(&mut blocks, &mut list_stack, level, math_block(formula));
            i = if j < total { j + 1 } else { j };
            continue;
        }

        if let Some(formula) = one_line_formula(stripped) {
            let level = list_indent_level(line);
            push_non_list_block(&mut blocks, &mut list_stack, level, math_block(formula));
            i += 1;
            continue;
        }

        if let Some(image) = image_line(stripped) {
            let image_url = match resolver.as_deref_mut() {
                Some(resolve) => resolve(&image.url, image.alt),
                None => image.url.into_owned(),
            };
            let level = list_indent_level(line);
            let block = image_block(image_url, image.alt);
            push_non_list_block(&mut blocks, &mut list_stack, level, block);
            i += 1;
            continue;
        }

        if let Some((heading_level, text)) = heading_of(lead) {
            let data = json!({ "level": heading_level });
            let block = rich_block("heading", data, text, resolver.as_deref_mut());
            push_non_list_block(&mut blocks, &mut list_stack, list_indent_level(line), block);
            i += 1;
            continue;
        }

        if let Some(item) = list_item_of(lead) {
            push_list_item(
                &mut blocks,
                &mut list_stack,
                list_indent_level(line),
                rich_block(item.ty, item.data, item.text, resolver.as_deref_mut()),
            );
            i += 1;
            continue;
        }

        if stripped == ">" {
            let beside = |at: Option<usize>| {
                at.and_then(|at| lines.get(at))
                    .is_some_and(|line| without_indent(line).starts_with('>'))
            };
            if beside(i.checked_sub(1)) || beside(Some(i + 1)) {
                i += 1;
                continue;
            }
        }

        if let Some(quote_text) = quote_text_of(lead) {
            let level = list_indent_level(line);
            let mut text = quote_text.to_string();
            i += 1;
            while let Some(more) = lines
                .get(i)
                .filter(|next| list_indent_level(next) == level && trim_blank(next) != ">")
                .and_then(|next| quote_text_of(without_indent(next)))
            {
                text.push('\n');
                text.push_str(more);
                i += 1;
            }
            let block = rich_block("quote", json!({}), &text, resolver.as_deref_mut());
            push_non_list_block(&mut blocks, &mut list_stack, level, block);
            continue;
        }

        let level = list_indent_level(line);
        while matches!(list_stack.last(), Some(&(top, _)) if top >= level) {
            list_stack.pop();
        }
        let in_a_list = !list_stack.is_empty();
        let keeps_indent = !in_a_list && lead.len() < line.len();
        let mut paragraph = if in_a_list { lead } else { line }.to_string();
        i += 1;
        while i < total && list_indent_level(lines[i]) >= level && !starts_own_block(&lines, i) {
            paragraph.truncate(paragraph.trim_end_matches([' ', '\t']).len());
            paragraph.push('\n');
            paragraph.push_str(if keeps_indent {
                lines[i]
            } else {
                without_indent(lines[i])
            });
            i += 1;
        }
        for block in parse_rich_blocks(&paragraph, resolver.as_deref_mut()) {
            push_non_list_block(&mut blocks, &mut list_stack, level, block);
        }
    }

    if let Some(code) = open_code.filter(|code| code.text.is_some()) {
        let level = code.level;
        push_non_list_block(&mut blocks, &mut list_stack, level, code.into_block());
    }

    continue_numbering(&mut blocks);
    blocks
}

fn list_start_number(digits: &str) -> u64 {
    match digits.len() {
        1..=9 if digits.bytes().all(|b| b.is_ascii_digit()) => digits.parse().unwrap_or(1),
        _ => 1,
    }
}

fn continue_numbering(blocks: &mut [Block]) {
    let mut previous: Option<u64> = None;
    for block in blocks {
        previous = if block.ty == "numbered_list" {
            if let Some(number) = previous {
                block.data["number"] = json!(number + 1);
            }
            block.data["number"].as_u64()
        } else {
            None
        };
        continue_numbering(&mut block.children);
    }
}

pub fn parse_plain_text_to_blocks(content: &str) -> Vec<Block> {
    let lines: Vec<&str> = {
        let v: Vec<&str> = content.lines().collect();
        if v.is_empty() {
            vec![""]
        } else {
            v
        }
    };
    lines
        .into_iter()
        .map(|line| Block::new("paragraph", json!({ "delta": [{ "insert": line }] })))
        .collect()
}

pub fn parse_content_to_blocks(content: &str, content_format: &str) -> Result<Vec<Block>, String> {
    let normalized = content_format.trim().to_lowercase();
    match normalized.as_str() {
        "markdown" | "md" => checked(|| parse_markdown_to_blocks(content, None)),
        "plain_text" | "plaintext" | "text" | "plain" => Ok(parse_plain_text_to_blocks(content)),
        _ => Err("content_format must be 'markdown' or 'plain_text'.".to_string()),
    }
}
