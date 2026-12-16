use std::borrow::Cow;

use crate::digits::plain_number;
use crate::fault::{Fault, Outcome, Place};
use crate::kind::Kind;
use crate::time::{Clock, Moment};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateValue {
    pub start: Moment,
    pub end: Option<Moment>,
    pub with_time: bool,
}

impl DateValue {
    pub fn single(start: Moment, with_time: bool) -> Self {
        DateValue {
            start,
            end: None,
            with_time,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    Number(f64),
    Boolean(bool),
    Date(DateValue),
    List(Vec<Value>),
    Nothing,
}

impl Value {
    pub fn number(value: f64) -> Value {
        if value.is_finite() {
            Value::Number(value)
        } else {
            Value::Nothing
        }
    }

    pub fn text(value: impl Into<String>) -> Value {
        Value::Text(value.into())
    }

    pub fn is_blank(&self) -> bool {
        match self {
            Value::Nothing => true,
            Value::Text(text) => text.is_empty(),
            Value::Number(number) => *number == 0.0,
            Value::Boolean(flag) => !flag,
            Value::List(items) => items.is_empty(),
            Value::Date(_) => false,
        }
    }

    pub fn holds(&self) -> bool {
        match self {
            Value::Date(_) => true,
            other => !other.is_blank(),
        }
    }

    pub fn as_number(&self, place: Place) -> Outcome<f64> {
        match self {
            Value::Number(number) => Ok(*number),
            Value::Nothing => Ok(0.0),
            Value::Boolean(flag) => Ok(f64::from(u8::from(*flag))),
            Value::Date(date) => Ok(date.start.0 as f64),
            Value::Text(text) => number_in_text(text)
                .ok_or_else(|| Fault::at(place, format!("{text:?} is not a number"))),
            Value::List(_) => Err(Fault::at(place, "A list is not a number")),
        }
    }

    pub fn as_text(&self, clock: &Clock) -> Cow<'_, str> {
        match self {
            Value::Text(text) => Cow::Borrowed(text),
            Value::Number(number) => Cow::Owned(plain_number(*number)),
            Value::Boolean(flag) => Cow::Borrowed(if *flag { "true" } else { "false" }),
            Value::Nothing => Cow::Borrowed(""),
            Value::Date(date) => {
                let pattern = if date.with_time {
                    "MMM D, YYYY h:mm A"
                } else {
                    "MMM D, YYYY"
                };
                Cow::Owned(clock.span(date, pattern))
            }
            Value::List(items) => Cow::Owned(
                items
                    .iter()
                    .map(|item| item.as_text(clock))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        }
    }

    pub fn as_date(&self, clock: &Clock, place: Place) -> Outcome<Option<DateValue>> {
        match self {
            Value::Date(date) => Ok(Some(*date)),
            Value::Nothing => Ok(None),
            Value::Number(number) => Ok(Some(DateValue::single(Moment(*number as i64), true))),
            Value::Text(text) => clock
                .read(text)
                .map(Some)
                .ok_or_else(|| Fault::at(place, format!("{text:?} is not a date"))),
            _ => Err(Fault::at(place, "This is not a date")),
        }
    }

    pub fn into_items(self) -> Vec<Value> {
        match self {
            Value::List(items) => items,
            Value::Nothing => Vec::new(),
            single => vec![single],
        }
    }

    pub fn weight(&self) -> usize {
        match self {
            Value::Text(text) => 1 + text.len(),
            Value::List(items) => 1 + items.iter().map(Value::weight).sum::<usize>(),
            _ => 1,
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Value::Text(_) => Kind::Text,
            Value::Number(_) => Kind::Number,
            Value::Boolean(_) => Kind::Boolean,
            Value::Date(_) => Kind::Date,
            Value::Nothing => Kind::Nothing,
            Value::List(items) => Kind::list_of(
                items
                    .iter()
                    .try_fold(Kind::Nothing, |kind, item| kind.merge(&item.kind()))
                    .unwrap_or(Kind::Unknown),
            ),
        }
    }
}

pub fn number_in_text(text: &str) -> Option<f64> {
    let text = text.trim();
    let digits_first = text
        .trim_start_matches(['+', '-'])
        .starts_with(|c: char| c.is_ascii_digit() || c == '.');
    digits_first
        .then(|| text.parse().ok())
        .flatten()
        .filter(|number: &f64| number.is_finite())
}

fn same_moment(a: Option<Moment>, b: Option<Moment>, with_time: bool, clock: &Clock) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => clock.compare(a, b, with_time).is_eq(),
        (None, None) => true,
        _ => false,
    }
}

pub fn same(a: &Value, b: &Value, clock: &Clock) -> bool {
    match (a, b) {
        (Value::Nothing, other) | (other, Value::Nothing) => other.is_blank(),
        (Value::Date(a), Value::Date(b)) => {
            let with_time = a.with_time || b.with_time;
            same_moment(Some(a.start), Some(b.start), with_time, clock)
                && same_moment(a.end, b.end, with_time, clock)
        }
        (Value::List(a), Value::List(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b, clock))
        }
        (a, b) => a == b,
    }
}
