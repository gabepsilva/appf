use crate::output::term_safe_line;
use crate::{Error, Result};

const LONGEST_EMOJI: usize = 32;
const ZERO_WIDTH_JOINER: char = '\u{200d}';
const EMOJI_STYLE: char = '\u{fe0f}';
const TEXT_STYLE: char = '\u{fe0e}';
const KEYCAP: char = '\u{20e3}';
const SKIN_TONES: std::ops::RangeInclusive<char> = '\u{1f3fb}'..='\u{1f3ff}';
const REGIONAL_INDICATORS: std::ops::RangeInclusive<char> = '\u{1f1e6}'..='\u{1f1ff}';
const TAGS: std::ops::RangeInclusive<char> = '\u{e0020}'..='\u{e007e}';
const CANCEL_TAG: char = '\u{e007f}';

const PICTOGRAPHS: [(u32, u32); 78] = [
    (0x00a9, 0x00a9),
    (0x00ae, 0x00ae),
    (0x203c, 0x203c),
    (0x2049, 0x2049),
    (0x2122, 0x2122),
    (0x2139, 0x2139),
    (0x2194, 0x2199),
    (0x21a9, 0x21aa),
    (0x231a, 0x231b),
    (0x2328, 0x2328),
    (0x2388, 0x2388),
    (0x23cf, 0x23cf),
    (0x23e9, 0x23f3),
    (0x23f8, 0x23fa),
    (0x24c2, 0x24c2),
    (0x25aa, 0x25ab),
    (0x25b6, 0x25b6),
    (0x25c0, 0x25c0),
    (0x25fb, 0x25fe),
    (0x2600, 0x2605),
    (0x2607, 0x2612),
    (0x2614, 0x2685),
    (0x2690, 0x2705),
    (0x2708, 0x2712),
    (0x2714, 0x2714),
    (0x2716, 0x2716),
    (0x271d, 0x271d),
    (0x2721, 0x2721),
    (0x2728, 0x2728),
    (0x2733, 0x2734),
    (0x2744, 0x2744),
    (0x2747, 0x2747),
    (0x274c, 0x274c),
    (0x274e, 0x274e),
    (0x2753, 0x2755),
    (0x2757, 0x2757),
    (0x2763, 0x2767),
    (0x2795, 0x2797),
    (0x27a1, 0x27a1),
    (0x27b0, 0x27b0),
    (0x27bf, 0x27bf),
    (0x2934, 0x2935),
    (0x2b05, 0x2b07),
    (0x2b1b, 0x2b1c),
    (0x2b50, 0x2b50),
    (0x2b55, 0x2b55),
    (0x3030, 0x3030),
    (0x303d, 0x303d),
    (0x3297, 0x3297),
    (0x3299, 0x3299),
    (0x1f000, 0x1f0ff),
    (0x1f10d, 0x1f10f),
    (0x1f12f, 0x1f12f),
    (0x1f16c, 0x1f171),
    (0x1f17e, 0x1f17f),
    (0x1f18e, 0x1f18e),
    (0x1f191, 0x1f19a),
    (0x1f1ad, 0x1f1e5),
    (0x1f201, 0x1f20f),
    (0x1f21a, 0x1f21a),
    (0x1f22f, 0x1f22f),
    (0x1f232, 0x1f23a),
    (0x1f23c, 0x1f23f),
    (0x1f249, 0x1f3fa),
    (0x1f400, 0x1f53d),
    (0x1f546, 0x1f64f),
    (0x1f680, 0x1f6ff),
    (0x1f774, 0x1f77f),
    (0x1f7d5, 0x1f7ff),
    (0x1f80c, 0x1f80f),
    (0x1f848, 0x1f84f),
    (0x1f85a, 0x1f85f),
    (0x1f888, 0x1f88f),
    (0x1f8ae, 0x1f8ff),
    (0x1f90c, 0x1f93a),
    (0x1f93c, 0x1f945),
    (0x1f947, 0x1faff),
    (0x1fc00, 0x1fffd),
];

fn is_pictograph(ch: char) -> bool {
    let code = u32::from(ch);
    PICTOGRAPHS
        .iter()
        .any(|&(first, last)| (first..=last).contains(&code))
}

fn take(chars: &[char], at: usize, wanted: impl Fn(char) -> bool) -> usize {
    match chars.get(at) {
        Some(&ch) if wanted(ch) => at + 1,
        _ => at,
    }
}

fn after_pictograph(chars: &[char], at: usize) -> usize {
    let at = take(chars, at, |ch| ch == EMOJI_STYLE || ch == TEXT_STYLE);
    let at = take(chars, at, |ch| SKIN_TONES.contains(&ch));
    let at = take(chars, at, |ch| ch == EMOJI_STYLE);
    let mut end = at;
    while chars.get(end).is_some_and(|ch| TAGS.contains(ch)) {
        end += 1;
    }
    match chars.get(end) {
        Some(&CANCEL_TAG) if end > at => end + 1,
        _ => at,
    }
}

fn end_of_emoji_element(chars: &[char], at: usize) -> Option<usize> {
    let first = *chars.get(at)?;
    if REGIONAL_INDICATORS.contains(&first) {
        return chars
            .get(at + 1)
            .filter(|ch| REGIONAL_INDICATORS.contains(*ch))
            .map(|_| at + 2);
    }
    if first.is_ascii_digit() || first == '#' || first == '*' {
        let at = take(chars, at + 1, |ch| ch == EMOJI_STYLE);
        return (chars.get(at) == Some(&KEYCAP)).then_some(at + 1);
    }
    is_pictograph(first).then(|| after_pictograph(chars, at + 1))
}

fn is_one_emoji(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0;
    loop {
        match end_of_emoji_element(&chars, at) {
            Some(end) if end == chars.len() => return true,
            Some(end) if chars[end] == ZERO_WIDTH_JOINER => at = end + 1,
            _ => return false,
        }
    }
}

pub fn check_emoji(emoji: &str) -> Result<()> {
    if emoji.chars().count() > LONGEST_EMOJI || !is_one_emoji(emoji) {
        return Err(Error::Validation(format!(
            "'{}' is not an emoji. Give one emoji, such as 😀, or use --icon, --file or --url.",
            term_safe_line(emoji)
        )));
    }
    Ok(())
}

pub fn is_web_address(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let has_host = |rest: &str| !rest.is_empty() && !rest.starts_with('/');
    lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .is_some_and(|rest| has_host(rest) && !url.chars().any(char::is_whitespace))
}

pub fn check_web_address(url: &str) -> Result<()> {
    if is_web_address(url) {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "'{}' is not a web address. Give one that starts with https:// or http://.",
        term_safe_line(url)
    )))
}

fn is_bare_host_address(url: &str) -> bool {
    let host = url.split(['/', '?', '#']).next().unwrap_or_default();
    let named = host.split('.').filter(|part| !part.is_empty()).count() >= 2;
    let before_first_dot = host.split('.').next().unwrap_or_default();
    !url.contains("://")
        && named
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains('@')
        && !before_first_dot.contains(':')
}

pub fn web_address_with_scheme(url: &str) -> Result<String> {
    let url = if is_bare_host_address(url) && !url.chars().any(char::is_whitespace) {
        format!("https://{url}")
    } else {
        url.to_string()
    };
    check_web_address(&url)?;
    Ok(url)
}
