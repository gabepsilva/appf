use serde_json::Value;

use crate::error::{Error, Result};

pub const MOST_RANGES: i128 = 1000;
const MOST_DIGITS: usize = 18;
pub const EXACT_VALUES: i64 = 1;
pub const RANGES: i64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Decimal {
    units: i128,
    scale: u32,
}

impl Decimal {
    fn parse(text: &str) -> Option<Decimal> {
        let text = text.trim();
        let (negative, digits) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let all_digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
        if whole.len() + fraction.len() == 0
            || whole.len() + fraction.len() > MOST_DIGITS
            || !all_digits(whole)
            || !all_digits(fraction)
        {
            return None;
        }
        let units: i128 = format!("{whole}{fraction}").parse().ok()?;
        let scale = u32::try_from(fraction.len()).ok()?;
        Some(Decimal {
            units: if negative { -units } else { units },
            scale,
        })
    }

    fn at_scale(self, scale: u32) -> i128 {
        self.units * 10_i128.pow(scale - self.scale)
    }

    fn text(units: i128, scale: u32) -> String {
        let sign = if units < 0 { "-" } else { "" };
        let digits = format!(
            "{:0>width$}",
            units.unsigned_abs(),
            width = scale as usize + 1
        );
        let (whole, fraction) = digits.split_at(digits.len() - scale as usize);
        let fraction = fraction.trim_end_matches('0');
        if fraction.is_empty() {
            format!("{sign}{whole}")
        } else {
            format!("{sign}{whole}.{fraction}")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberRange {
    pub start: String,
    pub end: String,
    pub interval: String,
}

impl Default for NumberRange {
    fn default() -> Self {
        NumberRange {
            start: "0".into(),
            end: "100".into(),
            interval: "10".into(),
        }
    }
}

impl NumberRange {
    pub fn new(start: &str, end: &str, interval: &str) -> Result<NumberRange> {
        let number = |text: &str, what: &str| {
            Decimal::parse(text).ok_or_else(|| {
                Error::Validation(format!(
                    "The {what} of the ranges must be a number, such as 10 or -2.5; '{}' is not.",
                    crate::output::term_safe_line(text)
                ))
            })
        };
        let (low, high, step) = (
            number(start, "start")?,
            number(end, "end")?,
            number(interval, "interval")?,
        );
        let scale = low.scale.max(high.scale).max(step.scale);
        let (low, high, step) = (
            low.at_scale(scale),
            high.at_scale(scale),
            step.at_scale(scale),
        );
        if high <= low {
            return Err(Error::Validation(
                "The end value must be greater than the start value.".into(),
            ));
        }
        if step <= 0 {
            return Err(Error::Validation(
                "Use an interval greater than zero.".into(),
            ));
        }
        if (high - low + step - 1) / step > MOST_RANGES {
            return Err(Error::Validation(format!(
                "Use a larger interval to create at most {MOST_RANGES} ranges."
            )));
        }
        Ok(NumberRange {
            start: Decimal::text(low, scale),
            end: Decimal::text(high, scale),
            interval: Decimal::text(step, scale),
        })
    }

    pub fn group_ids(&self) -> Vec<String> {
        let parse = |text: &str| Decimal::parse(text).unwrap_or(Decimal { units: 0, scale: 0 });
        let (low, high, step) = (parse(&self.start), parse(&self.end), parse(&self.interval));
        let scale = low.scale.max(high.scale).max(step.scale);
        let (low, high, step) = (
            low.at_scale(scale),
            high.at_scale(scale),
            step.at_scale(scale),
        );
        let text = |units| Decimal::text(units, scale);
        let mut ids = vec![format!("number_below_{}", text(low))];
        let mut from = low;
        while step > 0 && from < high && ids.len() as i128 <= MOST_RANGES {
            let to = (from + step).min(high);
            let closed = if to == high { "closed_" } else { "" };
            ids.push(format!(
                "number_interval_{closed}{}_{}",
                text(from),
                text(to)
            ));
            from = to;
        }
        ids.push(format!("number_above_{}", text(high)));
        ids
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberGroups {
    pub hide_empty: bool,
    pub mode: i64,
    pub range: NumberRange,
    pub descending: bool,
}

impl Default for NumberGroups {
    fn default() -> Self {
        NumberGroups {
            hide_empty: false,
            mode: RANGES,
            range: NumberRange::default(),
            descending: false,
        }
    }
}

impl NumberGroups {
    pub fn read(content: &str) -> NumberGroups {
        let Ok(stored) = serde_json::from_str::<Value>(content) else {
            return NumberGroups::default();
        };
        let default = NumberGroups::default();
        let text = |key: &str, default: &str| match stored.get(key) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(number)) => number.to_string(),
            _ => default.to_string(),
        };
        NumberGroups {
            hide_empty: stored
                .get("hide_empty")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            mode: stored
                .get("mode")
                .and_then(Value::as_i64)
                .unwrap_or(default.mode),
            range: NumberRange {
                start: text("range_start", &default.range.start),
                end: text("range_end", &default.range.end),
                interval: text("range_interval", &default.range.interval),
            },
            descending: stored
                .get("sort_descending")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    pub fn content(&self) -> String {
        let text = |value: &str| Value::String(value.to_string()).to_string();
        format!(
            "{{\"hide_empty\":{},\"mode\":{},\"range_start\":{},\"range_end\":{},\"range_interval\":{},\"sort_descending\":{}}}",
            self.hide_empty,
            self.mode,
            text(&self.range.start),
            text(&self.range.end),
            text(&self.range.interval),
            self.descending
        )
    }

    pub fn group_ids(&self, field_id: &str, values: &[f64]) -> Vec<String> {
        let mut groups = if self.mode == EXACT_VALUES {
            let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
            sorted.sort_by(f64::total_cmp);
            sorted.dedup();
            sorted
                .into_iter()
                .map(|value| format!("number_value_{value}"))
                .collect()
        } else {
            self.range.group_ids()
        };
        if self.descending {
            groups.reverse();
        }
        let mut ids = vec![field_id.to_string()];
        ids.extend(groups);
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_ranges_are_ten_wide_from_0_to_100_as_the_web_app_makes_them() {
        let ids = NumberRange::default().group_ids();
        assert_eq!(ids.len(), 12);
        assert_eq!(ids[0], "number_below_0");
        assert_eq!(ids[1], "number_interval_0_10");
        assert_eq!(ids[10], "number_interval_closed_90_100");
        assert_eq!(ids[11], "number_above_100");
    }

    #[test]
    fn a_last_range_that_does_not_fit_stops_at_the_end_and_is_closed() {
        let range = NumberRange::new("-10", "50", "25").unwrap();
        assert_eq!(
            range.group_ids(),
            [
                "number_below_-10",
                "number_interval_-10_15",
                "number_interval_15_40",
                "number_interval_closed_40_50",
                "number_above_50"
            ]
        );
        let one = NumberRange::new("0", "10", "20").unwrap();
        assert_eq!(one.group_ids()[1], "number_interval_closed_0_10");
    }

    #[test]
    fn decimal_ranges_are_named_without_rounding_errors() {
        let range = NumberRange::new("0", "0.7", "0.1").unwrap();
        let ids = range.group_ids();
        assert_eq!(ids[3], "number_interval_0.2_0.3");
        assert_eq!(ids[7], "number_interval_closed_0.6_0.7");
        assert_eq!(ids[8], "number_above_0.7");
        let quarters = NumberRange::new("0.50", "2", "0.25").unwrap();
        assert_eq!(quarters.start, "0.5");
        assert_eq!(quarters.group_ids()[2], "number_interval_0.75_1");
    }

    #[test]
    fn ranges_are_refused_as_the_web_app_refuses_them() {
        let refused = |start, end, interval| {
            NumberRange::new(start, end, interval)
                .unwrap_err()
                .to_string()
        };
        assert!(refused("10", "0", "5").contains("greater than the start"));
        assert!(refused("0", "10", "0").contains("greater than zero"));
        assert!(refused("0", "10", "-1").contains("greater than zero"));
        assert!(refused("0", "1000", "0.5").contains("at most 1000"));
        assert!(refused("a", "10", "1").contains("'a' is not"));
        assert!(NumberRange::new("0", "1000", "1").is_ok());
    }

    #[test]
    fn exact_values_are_one_group_each_and_descending_turns_the_order_round() {
        let exact = NumberGroups {
            mode: EXACT_VALUES,
            descending: true,
            ..NumberGroups::default()
        };
        assert_eq!(
            exact.group_ids("f", &[3.0, -5.0, 2.5, 3.0, 120.0]),
            [
                "f",
                "number_value_120",
                "number_value_3",
                "number_value_2.5",
                "number_value_-5"
            ]
        );
    }

    #[test]
    fn the_settings_are_read_and_written_as_the_web_app_stores_them() {
        let stored = "{\"hide_empty\":false,\"mode\":2,\"range_start\":\"-10\",\"range_end\":\"50\",\"range_interval\":\"25\",\"sort_descending\":true}";
        let groups = NumberGroups::read(stored);
        assert_eq!(groups.range, NumberRange::new("-10", "50", "25").unwrap());
        assert!(groups.descending);
        assert_eq!(groups.content(), stored);
        assert_eq!(NumberGroups::read(""), NumberGroups::default());
    }
}
