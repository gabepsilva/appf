use appf_core::collab_edit::{
    CellField, FIELD_TYPE_CHECKBOX, FIELD_TYPE_CHECKLIST, FIELD_TYPE_MEDIA,
    FIELD_TYPE_MULTI_SELECT, FIELD_TYPE_NUMBER, FIELD_TYPE_PERSON, FIELD_TYPE_RELATION,
    FIELD_TYPE_TIME,
};
use appf_core::{Error, Result};
use serde_json::{json, Value};

pub fn parse_cell_arg(arg: &str) -> Result<(String, String)> {
    match arg.split_once('=') {
        Some((key, value)) if !key.trim().is_empty() => {
            Ok((key.trim().to_string(), value.to_string()))
        }
        _ => Err(Error::Validation(format!(
            "'{arg}' is not a cell. Write it as 'Field name=value'."
        ))),
    }
}

const MAX_NUMBER_DIGITS: usize = 28;
const MAX_EXPONENT: i64 = 100;

#[derive(Debug, PartialEq, Eq)]
enum NotANumber {
    Malformed,
    TooManyDigits,
}

fn all_digits(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit())
}

fn plain_number(text: &str) -> std::result::Result<String, NotANumber> {
    let (sign, unsigned) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.strip_prefix('+').unwrap_or(text)),
    };
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => {
            let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            if digits.is_empty() || !all_digits(digits) {
                return Err(NotANumber::Malformed);
            }
            (mantissa, exponent.parse::<i64>().unwrap_or(i64::MAX))
        }
        None => (unsigned, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut digits = format!("{whole}{fraction}");
    if digits.is_empty() || !all_digits(&digits) {
        return Err(NotANumber::Malformed);
    }
    if digits.bytes().all(|b| b == b'0') {
        return Ok("0".to_string());
    }
    if !(-MAX_EXPONENT..=MAX_EXPONENT).contains(&exponent) {
        return Err(NotANumber::TooManyDigits);
    }
    let shift = exponent.unsigned_abs() as usize;
    let mut point = whole.len();
    if exponent < 0 {
        digits.insert_str(0, &"0".repeat(shift));
    } else {
        point += shift;
        digits.push_str(&"0".repeat(point.saturating_sub(digits.len())));
    }
    let (whole, fraction) = digits.split_at(point);
    let whole = whole.trim_start_matches('0');
    if whole.len() + fraction.len() > MAX_NUMBER_DIGITS {
        return Err(NotANumber::TooManyDigits);
    }
    let whole = if whole.is_empty() { "0" } else { whole };
    Ok(if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    })
}

fn number_value(field: &CellField, text: &str) -> Result<Value> {
    if text.is_empty() {
        return Ok(json!(""));
    }
    plain_number(text).map(Value::String).map_err(|reason| {
        Error::Validation(match reason {
            NotANumber::Malformed => format!(
                "Field {:?} is a number: use digits such as 42, -3.5 or 1.5e3, with no currency sign, \
                 percent sign or thousands separator, not {text:?}.",
                field.name
            ),
            NotANumber::TooManyDigits => format!(
                "Field {:?} is a number: use at most {MAX_NUMBER_DIGITS} digits, not {text:?}.",
                field.name
            ),
        })
    })
}

pub fn milliseconds(text: &str) -> Option<i64> {
    const SECOND: i64 = 1000;
    const MINUTE: i64 = 60 * SECOND;
    const HOUR: i64 = 60 * MINUTE;
    let text = text.trim();
    if let Ok(plain) = text.parse::<i64>() {
        return Some(plain);
    }
    if text.contains(':') {
        let parts: Vec<i64> = text
            .split(':')
            .map(|part| {
                part.parse()
                    .ok()
                    .filter(|_| all_digits(part) && part.len() <= 2)
            })
            .collect::<Option<_>>()?;
        let (hours, minutes, seconds) = match parts.as_slice() {
            [hours, minutes] => (*hours, *minutes, 0),
            [hours, minutes, seconds] => (*hours, *minutes, *seconds),
            _ => return None,
        };
        let fits = hours < 24 && minutes < 60 && seconds < 60;
        return fits.then_some(hours * HOUR + minutes * MINUTE + seconds * SECOND);
    }
    let mut left = text;
    let (mut hours, mut minutes) = (None, None);
    while !left.trim_start().is_empty() {
        let part = left.trim_start();
        let (number, rest) = part.split_at(part.find(['h', 'm'])?);
        let value: i64 = number.parse().ok().filter(|_| all_digits(number))?;
        let (slot, size) = if rest.starts_with('h') {
            (&mut hours, HOUR)
        } else {
            (&mut minutes, MINUTE)
        };
        if slot.replace(value.checked_mul(size)?).is_some() {
            return None;
        }
        left = &rest[1..];
    }
    hours.unwrap_or(0i64).checked_add(minutes.unwrap_or(0))
}

pub fn cell_value(field: &CellField, raw: &str) -> Result<Value> {
    let trimmed = raw.trim();
    let is_json = trimmed.starts_with('[') || trimmed.starts_with('{');
    Ok(match field.field_type {
        FIELD_TYPE_CHECKBOX => match trimmed.to_lowercase().as_str() {
            "true" | "yes" | "1" | "x" | "checked" => json!(true),
            "false" | "no" | "0" | "" | "unchecked" => json!(false),
            _ => {
                return Err(Error::Validation(format!(
                    "Field {:?} is a checkbox: use true or false, not {raw:?}.",
                    field.name
                )))
            }
        },
        FIELD_TYPE_MULTI_SELECT | FIELD_TYPE_CHECKLIST if is_json => serde_json::from_str(trimmed)
            .map_err(|e| Error::Validation(format!("Field {:?}: bad JSON ({e}).", field.name)))?,
        FIELD_TYPE_MULTI_SELECT | FIELD_TYPE_CHECKLIST => Value::Array(
            trimmed
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| json!(s))
                .collect(),
        ),
        FIELD_TYPE_NUMBER => number_value(field, trimmed)?,
        FIELD_TYPE_RELATION | FIELD_TYPE_PERSON | FIELD_TYPE_MEDIA => serde_json::from_str(trimmed)
            .map_err(|e| Error::Validation(format!("Field {:?}: bad JSON ({e}).", field.name)))?,
        FIELD_TYPE_TIME if trimmed.is_empty() => json!(""),
        FIELD_TYPE_TIME => json!(milliseconds(trimmed).ok_or_else(|| {
            Error::Validation(format!(
                "Field {:?} holds a length of time: use 1h30m, 45m or 08:30, not {raw:?}.",
                field.name
            ))
        })?),
        2 if trimmed.starts_with('{') => serde_json::from_str(trimmed)
            .map_err(|e| Error::Validation(format!("Field {:?}: bad JSON ({e}).", field.name)))?,
        _ => Value::String(raw.to_string()),
    })
}

pub fn normalize_fields(data: &Value) -> Value {
    let Some(items) = data.as_array() else {
        return Value::Array(Vec::new());
    };
    let fixed = items
        .iter()
        .map(|item| {
            let mut item = item.clone();
            if let Some(map) = item.as_object_mut() {
                if let Some(id) = map.get("field_type_id").cloned() {
                    map.insert("field_type".into(), id);
                }
                if !map.contains_key("type_option_data") {
                    if let Some(option) = map.get("type_option").cloned() {
                        map.insert("type_option_data".into(), option);
                    }
                }
            }
            item
        })
        .collect();
    Value::Array(fixed)
}

pub fn short(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .collect();
    if flat.chars().count() <= max {
        flat
    } else {
        let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

fn checklist_tasks(value: &Value) -> Option<String> {
    let tasks = value.get("options")?.as_array()?;
    let ticked = value.get("selected_option_ids")?.as_array()?;
    let shown: Vec<String> = tasks
        .iter()
        .map(|task| {
            let is_ticked = task.get("id").is_some_and(|id| ticked.contains(id));
            let name = task.get("name").and_then(Value::as_str).unwrap_or_default();
            format!("[{}] {name}", if is_ticked { "x" } else { " " })
        })
        .collect();
    Some(shown.join(", "))
}

fn checklist_tasks_in_text(text: &str) -> Option<String> {
    if !text.starts_with('{') {
        return None;
    }
    checklist_tasks(&serde_json::from_str(text).ok()?)
}

fn reminder_text(reminder: &Value) -> String {
    let text = |key: &str| reminder.get(key).and_then(Value::as_str);
    match (text("option"), text("scheduled_at")) {
        (Some(option), Some(at)) => format!("reminder {option}, at {at}"),
        _ if reminder.get("in_your_reminders") == Some(&Value::Null) => {
            "reminder, unknown: your reminders could not be read".to_string()
        }
        _ => "reminder, not in your reminders".to_string(),
    }
}

pub fn display_cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => checklist_tasks_in_text(s).unwrap_or_else(|| s.clone()),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => items
            .iter()
            .map(display_cell)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(map) if map.contains_key("start") => {
            let day_alone = map.get("include_time").and_then(Value::as_bool) == Some(false);
            let pick = |datetime: &str, date: &str, raw: &str| {
                [if day_alone { date } else { datetime }, date, raw]
                    .iter()
                    .find_map(|k| {
                        map.get(*k)
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
                    .map(str::to_string)
            };
            let start =
                pick("pretty_start_datetime", "pretty_start_date", "start").unwrap_or_default();
            let dates = match (
                map.get("shown").and_then(Value::as_str),
                pick("pretty_end_datetime", "pretty_end_date", "end"),
            ) {
                (Some(shown), _) => shown.to_string(),
                (None, Some(end)) if !start.is_empty() => format!("{start} -> {end}"),
                (None, _) => start,
            };
            match map.get("reminder").map(reminder_text) {
                Some(reminder) => format!("{dates} ({reminder})"),
                None => dates,
            }
        }
        Value::Object(_) => checklist_tasks(value).unwrap_or_else(|| value.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_shows_the_text_of_the_web_app_when_it_has_one_and_its_reminder_after_it() {
        let cell = json!({"start": "2026-12-18T15:30:00+00:00",
            "pretty_start_datetime": "2026-12-18 15:30:00 UTC", "shown": "Dec 18, 2026 15:30",
            "reminder": {"id": "r1", "option": "atTimeOfEvent", "scheduled_at": "2026-12-18T15:30:00+00:00"}});
        assert_eq!(
            display_cell(&cell),
            "Dec 18, 2026 15:30 (reminder atTimeOfEvent, at 2026-12-18T15:30:00+00:00)"
        );
    }

    #[test]
    fn a_date_with_a_reminder_shows_its_option_and_time_or_that_it_is_not_yours() {
        let yours = json!({"start": "2027-03-10T10:00:00+00:00", "pretty_start_datetime": "2027-03-10 10:00",
            "reminder": {"id": "r1", "option": "oneHourBefore", "scheduled_at": "2027-03-10T09:00:00+00:00"}});
        assert_eq!(
            display_cell(&yours),
            "2027-03-10 10:00 (reminder oneHourBefore, at 2027-03-10T09:00:00+00:00)"
        );
        let theirs = json!({"start": "2027-03-10T10:00:00+00:00", "pretty_start_datetime": "2027-03-10 10:00",
            "reminder": {"id": "r1", "option": null, "scheduled_at": null, "in_your_reminders": false}});
        assert_eq!(
            display_cell(&theirs),
            "2027-03-10 10:00 (reminder, not in your reminders)"
        );
    }

    #[test]
    fn a_date_whose_reminders_could_not_be_read_shows_its_reminder_as_unknown() {
        let unknown = json!({"start": "2027-03-10T10:00:00+00:00", "pretty_start_datetime": "2027-03-10 10:00",
            "reminder": {"id": "r1", "option": null, "scheduled_at": null, "in_your_reminders": null}});
        assert_eq!(
            display_cell(&unknown),
            "2027-03-10 10:00 (reminder, unknown: your reminders could not be read)"
        );
    }

    fn number() -> CellField {
        CellField {
            id: "n1".into(),
            name: "N".into(),
            field_type: FIELD_TYPE_NUMBER,
            content: json!({}),
        }
    }

    #[test]
    fn a_length_of_time_is_read_as_milliseconds() {
        for (given, read) in [
            ("1h30m", Some(5_400_000)),
            ("1h 30m", Some(5_400_000)),
            ("45m", Some(2_700_000)),
            ("2h", Some(7_200_000)),
            ("08:30", Some(30_600_000)),
            ("00:00:05", Some(5000)),
            ("5000", Some(5000)),
            ("1h2h", None),
            ("25:00", None),
            ("1.5h", None),
            ("soon", None),
        ] {
            assert_eq!(milliseconds(given), read, "{given:?}");
        }
    }

    #[test]
    fn a_number_is_stored_as_plain_digits_with_the_same_value() {
        for (given, stored) in [
            ("42", "42"),
            (" 42 ", "42"),
            ("007", "7"),
            ("+5", "5"),
            ("-3.50", "-3.50"),
            (".5", "0.5"),
            ("-.5", "-0.5"),
            ("5.", "5"),
            ("0", "0"),
            ("0.00", "0"),
            ("-0", "0"),
            ("1.5e3", "1500"),
            ("1E5", "100000"),
            ("-2.5e-3", "-0.0025"),
            ("12.345e1", "123.45"),
            ("12.345e+3", "12345"),
            ("123e-2", "1.23"),
            (
                "1234567890123456789012345678",
                "1234567890123456789012345678",
            ),
            ("", ""),
            ("  ", ""),
        ] {
            assert_eq!(
                cell_value(&number(), given).expect(given),
                json!(stored),
                "{given:?}"
            );
        }
    }

    #[test]
    fn text_that_would_be_stored_as_another_number_is_refused() {
        for given in [
            "abc",
            "12abc",
            "1,234",
            "3,5",
            "1.234.567",
            "1 000",
            "$5",
            "5 €",
            "50%",
            "--1",
            "-",
            ".",
            "e5",
            "1e",
            "1e+",
            "1e2.5",
            "NaN",
            "inf",
            "0x10",
            "1_000",
            "−5",
            "５",
            "{\"a\":1}",
        ] {
            let err = cell_value(&number(), given).expect_err(given).to_string();
            assert!(
                err.contains("use digits such as 42, -3.5 or 1.5e3"),
                "{err}"
            );
            assert!(err.contains(&format!("{given:?}")), "{err}");
        }
    }

    #[test]
    fn a_number_too_long_to_be_stored_exactly_is_refused() {
        for given in [
            "12345678901234567890123456789",
            "1e28",
            "1e-29",
            "1e999999999999999999999",
            "1e-999999999999999999999",
        ] {
            let err = cell_value(&number(), given).expect_err(given).to_string();
            assert!(err.contains("use at most 28 digits"), "{err}");
        }
    }
}
