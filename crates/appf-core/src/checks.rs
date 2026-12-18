use crate::output::term_safe_line;
use crate::{Error, Result};

const LONGEST_EMOJI: usize = 32;

pub fn check_emoji(emoji: &str) -> Result<()> {
    let refused = emoji.is_empty()
        || emoji.chars().count() > LONGEST_EMOJI
        || emoji
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        || emoji.is_ascii();
    if refused {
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
