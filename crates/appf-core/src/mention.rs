use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use serde_json::{json, Map, Value};

pub const MENTION_CHAR: &str = "@";

const SUB_PAGE_TARGET: &str = "subpage:";

pub const REMINDER_OPTIONS: [&str; 12] = [
    "none",
    "atTimeOfEvent",
    "fiveMinsBefore",
    "tenMinsBefore",
    "fifteenMinsBefore",
    "thirtyMinsBefore",
    "oneHourBefore",
    "twoHoursBefore",
    "onDayOfEvent",
    "oneDayBefore",
    "twoDaysBefore",
    "oneWeekBefore",
];

pub const TIMED_REMINDERS: [&str; 7] = [
    "atTimeOfEvent",
    "fiveMinsBefore",
    "tenMinsBefore",
    "fifteenMinsBefore",
    "thirtyMinsBefore",
    "oneHourBefore",
    "twoHoursBefore",
];

const PAGE_LINK_KEYS: [&str; 5] = [
    "database_id",
    "database_view_id",
    "database_row_id",
    "row_id",
    "row_document_id",
];

fn number(text: &str, len: usize, min: u32, max: u32) -> Option<u32> {
    if text.len() != len || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| (min..=max).contains(n))
}

fn split_zone(time: &str) -> (&str, &str) {
    if let Some(rest) = time.strip_suffix('Z') {
        return (rest, "Z");
    }
    match time.rfind(['+', '-']) {
        Some(at) => (&time[..at], &time[at..]),
        None => (time, ""),
    }
}

fn valid_zone(zone: &str) -> bool {
    if zone.is_empty() || zone == "Z" {
        return true;
    }
    let Some((hours, minutes)) = zone[1..].split_once(':') else {
        return false;
    };
    number(hours, 2, 0, 14).is_some() && number(minutes, 2, 0, 59).is_some()
}

pub fn date_value(input: &str) -> Result<(String, bool), String> {
    date_value_in(input, &TimeZone::system())
}

fn zoned_text(zone: &TimeZone, local: &str) -> Option<String> {
    let when: DateTime = local.parse().ok()?;
    let zoned = when.to_zoned(zone.clone()).ok()?;
    let minutes = zoned.offset().seconds() / 60;
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.abs();
    Some(format!(
        "{}{sign}{:02}:{:02}",
        zoned.datetime().strftime("%Y-%m-%dT%H:%M:%S%.3f"),
        minutes / 60,
        minutes % 60
    ))
}

pub fn date_value_in(input: &str, local_zone: &TimeZone) -> Result<(String, bool), String> {
    let input = input.trim();
    let bad = || {
        format!(
            "'{input}' is not a date. Write YYYY-MM-DD, or YYYY-MM-DDTHH:MM to show a time too."
        )
    };
    let (date, time) = match input.split_once(['T', ' ']) {
        Some((date, time)) => (date, Some(time)),
        None => (input, None),
    };
    let mut parts = date.split('-');
    let (year, month, day) = (parts.next(), parts.next(), parts.next());
    let valid = parts.next().is_none()
        && year.and_then(|y| number(y, 4, 0, 9999)).is_some()
        && month.and_then(|m| number(m, 2, 1, 12)).is_some()
        && day.and_then(|d| number(d, 2, 1, 31)).is_some();
    if !valid || date.parse::<jiff::civil::Date>().is_err() {
        return Err(bad());
    }
    let Some(time) = time else {
        return Ok((format!("{date}T00:00:00.000"), false));
    };
    let (time, zone) = split_zone(time);
    let (time, millis) = match time.split_once('.') {
        Some((time, millis)) if number(millis, 3, 0, 999).is_some() => (time, millis),
        Some(_) => return Err(bad()),
        None => (time, "000"),
    };
    let fields: Vec<&str> = time.split(':').collect();
    let (hour, minute, second) = match fields.as_slice() {
        [h, m] => (*h, *m, "00"),
        [h, m, s] => (*h, *m, *s),
        _ => return Err(bad()),
    };
    if number(hour, 2, 0, 23).is_none()
        || number(minute, 2, 0, 59).is_none()
        || number(second, 2, 0, 59).is_none()
        || !valid_zone(zone)
    {
        return Err(bad());
    }
    let local = format!("{date}T{hour}:{minute}:{second}.{millis}");
    let stored = match zone {
        "" => zoned_text(local_zone, &local).ok_or_else(bad)?,
        zone => format!("{local}{zone}"),
    };
    Ok((stored, true))
}

pub fn reminder_option(name: &str) -> Result<&'static str, String> {
    REMINDER_OPTIONS
        .into_iter()
        .find(|option| *option == name)
        .ok_or_else(|| {
            format!(
                "'{name}' is not a reminder. Write one of: {}.",
                REMINDER_OPTIONS.join(", ")
            )
        })
}

pub fn timed_reminder_without_time(name: &str, include_time: bool) -> Result<bool, String> {
    let option = reminder_option(name)?;
    Ok(TIMED_REMINDERS.contains(&option) && !include_time)
}

pub fn date_mention(
    start: &str,
    end: Option<&str>,
    reminder: Option<&str>,
) -> Result<Value, String> {
    let (date, include_time) = date_value(start)?;
    if let Some(name) = reminder {
        if timed_reminder_without_time(name, include_time)? {
            return Err(format!(
                "The reminder {name} needs a time: write date:YYYY-MM-DDTHH:MM?reminder={name}."
            ));
        }
    }
    let mut mention = json!({"type": "date", "date": date, "include_time": include_time});
    if let Some(end) = end {
        mention["end"] = json!(date_value(end)?.0);
    }
    if let Some(name) = reminder {
        add_reminder(&mut mention, name)?;
    }
    Ok(mention)
}

pub fn add_reminder(mention: &mut Value, name: &str) -> Result<(), String> {
    let option = reminder_option(name)?;
    if option != "none" {
        mention["reminder_id"] = json!(uuid::Uuid::new_v4().to_string());
        mention["reminder_option"] = json!(option);
    }
    Ok(())
}

fn date_target(rest: &str) -> Result<Value, String> {
    let (dates, query) = match rest.split_once('?') {
        Some((dates, query)) => (dates, Some(query)),
        None => (rest, None),
    };
    let reminder = match query {
        None => None,
        Some(query) => Some(query.strip_prefix("reminder=").ok_or_else(|| {
            format!("'?{query}' is not known after a date. Write ?reminder=NAME.")
        })?),
    };
    let (start, end) = match dates.split_once('/') {
        Some((start, end)) => (start, Some(end)),
        None => (dates, None),
    };
    date_mention(start, end, reminder)
}

pub fn is_web_address(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

pub fn mention_of_target(target: &str, label: &str) -> Result<Value, String> {
    let target = target.trim();
    if is_web_address(target) {
        return Ok(json!({"type": "externalLink", "url": target}));
    }
    if let Some(rest) = target.strip_prefix("date:") {
        return date_target(rest);
    }
    if let Some(who) = target.strip_prefix("person:") {
        let who = who.trim();
        if who.is_empty() {
            return Err("`person:` needs the id, email or name of a member.".into());
        }
        return Ok(json!({"type": "person", "person_id": who, "person_name": label}));
    }
    if let Some(page) = target.strip_prefix(SUB_PAGE_TARGET) {
        return match page.trim() {
            "" => Err("`subpage:` needs the id or path of a page.".into()),
            page if page.contains('#') => Err(format!(
                "A sub-page mention names a whole page, not a block: write subpage:PAGE without '#', not '{target}'."
            )),
            page => Ok(json!({"type": "childPage", "page_id": page})),
        };
    }
    let (page, block) = match target.split_once('#') {
        Some((page, block)) => (page.trim(), Some(block.trim())),
        None => (target, None),
    };
    if page.is_empty() {
        return Err(
            "A mention needs a page, `subpage:`, `date:`, `person:` or a web address.".into(),
        );
    }
    let mut mention = json!({"type": "page", "page_id": page});
    if let Some(block) = block.filter(|block| !block.is_empty()) {
        mention["block_id"] = json!(block);
    }
    Ok(mention)
}

fn text_of<'v>(mention: &'v Map<String, Value>, key: &str) -> &'v str {
    mention.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn has_time(raw: &str) -> bool {
    raw.len() > 10
}

fn written_date(raw: &str, include_time: bool) -> Option<String> {
    let (value, _) = date_value(raw).ok()?;
    if include_time && has_time(raw) {
        Some(raw.to_string())
    } else {
        Some(value[..10].to_string())
    }
}

pub fn target_of_mention(mention: &Value) -> Option<String> {
    let mention = mention.as_object()?;
    match text_of(mention, "type") {
        "page" => {
            if PAGE_LINK_KEYS
                .iter()
                .any(|key| !text_of(mention, key).is_empty())
            {
                return None;
            }
            let page = text_of(mention, "page_id");
            if page.is_empty() {
                return None;
            }
            match text_of(mention, "block_id") {
                "" => Some(page.to_string()),
                block => Some(format!("{page}#{block}")),
            }
        }
        "childPage" => match text_of(mention, "page_id") {
            "" => None,
            page => Some(format!("{SUB_PAGE_TARGET}{page}")),
        },
        "date" => {
            let include_time = mention
                .get("include_time")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut target = format!(
                "date:{}",
                written_date(text_of(mention, "date"), include_time)?
            );
            if let Some(end) = mention.get("end").and_then(Value::as_str) {
                if !end.is_empty() {
                    target.push('/');
                    target.push_str(&written_date(end, include_time)?);
                }
            }
            let option = text_of(mention, "reminder_option");
            if !text_of(mention, "reminder_id").is_empty() && !matches!(option, "" | "none") {
                reminder_option(option).ok()?;
                target.push_str("?reminder=");
                target.push_str(option);
            }
            Some(target)
        }
        "person" => match text_of(mention, "person_id") {
            "" => None,
            id => Some(format!("person:{id}")),
        },
        "externalLink" => {
            let url = text_of(mention, "url");
            is_web_address(url).then(|| url.to_string())
        }
        _ => None,
    }
}

pub fn fill_person_place(mention: &mut Value, page_id: &str, block_id: Option<&str>) {
    let Some(mention) = mention.as_object_mut() else {
        return;
    };
    if text_of(mention, "type") != "person" {
        return;
    }
    if text_of(mention, "page_id").is_empty() {
        mention.insert("page_id".into(), json!(page_id));
    }
    if let Some(block) = block_id {
        if text_of(mention, "block_id").is_empty() {
            mention.insert("block_id".into(), json!(block));
        }
    }
}

pub fn is_uuid(text: &str) -> bool {
    uuid::Uuid::parse_str(text).is_ok() && text.len() == 36
}
