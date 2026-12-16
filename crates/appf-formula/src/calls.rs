use std::cmp::Ordering;

use regex::{Captures, Regex, RegexBuilder};

use crate::digits::{compact, money, percent, round_to, with_commas};
use crate::fault::{Fault, Outcome, Place};
use crate::order::compare_for_sort;
use crate::run::Runner;
use crate::time::{Moment, Unit};
use crate::value::{number_in_text, same, DateValue, Value};

const LONGEST_PATTERN: usize = 4096;
const BIGGEST_PATTERN: usize = 1 << 20;
const MOST_REPEATS: f64 = 10_000.0;

struct Call<'a, 'b> {
    runner: &'a Runner<'b>,
    name: &'a str,
    values: Vec<Value>,
    place: Place,
}

pub fn call(runner: &Runner, name: &str, values: Vec<Value>, place: Place) -> Outcome<Value> {
    let call = Call {
        runner,
        name,
        values,
        place,
    };
    let found = match call.logic() {
        Some(value) => Some(value),
        None => match call.text_call() {
            Some(value) => Some(value),
            None => match call.number_call() {
                Some(value) => Some(value),
                None => match call.date_call() {
                    Some(value) => Some(value),
                    None => call.list_call(),
                },
            },
        },
    };
    found.unwrap_or_else(|| Err(Fault::at(place, format!("There is no function {name}()"))))
}

impl Call<'_, '_> {
    fn fault(&self, message: impl Into<String>) -> Fault {
        Fault::at(self.place, message)
    }

    fn value(&self, index: usize) -> &Value {
        self.values.get(index).unwrap_or(&Value::Nothing)
    }

    fn text(&self, index: usize) -> String {
        self.value(index).as_text(self.runner.clock).into_owned()
    }

    fn number(&self, index: usize) -> Outcome<f64> {
        self.value(index).as_number(self.place)
    }

    fn places(&self, index: usize) -> Outcome<Option<usize>> {
        if index >= self.values.len() {
            return Ok(None);
        }
        Ok(Some(self.number(index)?.trunc().clamp(0.0, 20.0) as usize))
    }

    fn date(&self, index: usize) -> Outcome<Option<DateValue>> {
        self.value(index).as_date(self.runner.clock, self.place)
    }

    fn items(&self, index: usize) -> Vec<Value> {
        self.value(index).clone().into_items()
    }

    fn logic(&self) -> Option<Outcome<Value>> {
        let equal = || same(self.value(0), self.value(1), self.runner.clock);
        Some(Ok(match self.name {
            "empty" if self.values.is_empty() => Value::Nothing,
            "empty" => Value::Boolean(self.value(0).is_blank()),
            "equal" => Value::Boolean(equal()),
            "unequal" => Value::Boolean(!equal()),
            "not" => Value::Boolean(!self.value(0).holds()),
            "id" => Value::text(self.runner.row),
            _ => return None,
        }))
    }

    fn text_call(&self) -> Option<Outcome<Value>> {
        Some(match self.name {
            "length" => Ok(Value::Number(match self.value(0) {
                Value::List(items) => items.len() as f64,
                other => other.as_text(self.runner.clock).chars().count() as f64,
            })),
            "substring" => self.substring(),
            "contains" => Ok(Value::Boolean(self.text(0).contains(&self.text(1)))),
            "test" => self
                .pattern()
                .map(|pattern| Value::Boolean(pattern.is_match(&self.text(0)))),
            "match" => self.pattern().map(|pattern| {
                let text = self.text(0);
                let found = pattern.find_iter(&text).map(|m| Value::text(m.as_str()));
                Value::List(found.collect())
            }),
            "replace" => self.replaced(1),
            "replaceAll" => self.replaced(0),
            "lower" => Ok(Value::Text(self.text(0).to_lowercase())),
            "upper" => Ok(Value::Text(self.text(0).to_uppercase())),
            "trim" => Ok(Value::text(self.text(0).trim())),
            "repeat" => self.repeated(),
            "style" | "unstyle" | "format" => Ok(Value::Text(self.text(0))),
            "split" => self.pieces(),
            "join" => {
                let items = self.items(0);
                let parts: Vec<_> = items
                    .iter()
                    .map(|item| item.as_text(self.runner.clock))
                    .collect();
                let between = self.text(1);
                self.runner
                    .charge(between.len() * parts.len(), self.place)
                    .map(|()| Value::Text(parts.join(&between)))
            }
            "toNumber" => Ok(match self.value(0) {
                number @ Value::Number(_) => number.clone(),
                Value::Boolean(flag) => Value::Number(f64::from(u8::from(*flag))),
                Value::Date(date) => Value::Number(date.start.0 as f64),
                Value::Text(text) => {
                    number_in_text(&text.replace(',', "")).map_or(Value::Nothing, Value::Number)
                }
                _ => Value::Nothing,
            }),
            _ => return None,
        })
    }

    fn substring(&self) -> Outcome<Value> {
        let letters: Vec<char> = self.text(0).chars().collect();
        let at = |number: f64| number.trunc().clamp(0.0, letters.len() as f64) as usize;
        let from = at(self.number(1)?);
        let to = if self.values.len() > 2 {
            at(self.number(2)?)
        } else {
            letters.len()
        };
        let part = &letters[from.min(to)..from.max(to)];
        Ok(Value::Text(part.iter().collect()))
    }

    fn repeated(&self) -> Outcome<Value> {
        let text = self.text(0);
        let times = self.number(1)?.trunc().clamp(0.0, MOST_REPEATS) as usize;
        self.runner.charge(text.len() * times, self.place)?;
        Ok(Value::Text(text.repeat(times)))
    }

    fn pieces(&self) -> Outcome<Value> {
        let (text, separator) = (self.text(0), self.text(1));
        let pieces: Vec<Value> = if text.is_empty() {
            Vec::new()
        } else if separator.is_empty() {
            text.chars().map(Value::text).collect()
        } else {
            text.split(&separator).map(Value::text).collect()
        };
        self.runner.charge(pieces.len(), self.place)?;
        Ok(Value::List(pieces))
    }

    fn pattern(&self) -> Outcome<Regex> {
        let written = self.text(1);
        if written.len() > LONGEST_PATTERN {
            return Err(self.fault("The regular expression is too long"));
        }
        RegexBuilder::new(&with_ascii_classes(&written))
            .size_limit(BIGGEST_PATTERN)
            .build()
            .map_err(|_| {
                self.fault(format!(
                    "{written:?} is not a regular expression that can be used here"
                ))
            })
    }

    fn replaced(&self, most: usize) -> Outcome<Value> {
        let pattern = self.pattern()?;
        let (text, replacement) = (self.text(0), self.text(2));
        let mut out = String::new();
        let mut done = 0;
        for (count, found) in pattern.captures_iter(&text).enumerate() {
            if most > 0 && count == most {
                break;
            }
            let Some(whole) = found.get(0) else { continue };
            let before = out.len();
            out.push_str(&text[done..whole.start()]);
            fill_replacement(&mut out, &replacement, &found, &text);
            done = whole.end();
            self.runner.charge(out.len() - before, self.place)?;
        }
        out.push_str(&text[done..]);
        Ok(Value::Text(out))
    }

    fn number_call(&self) -> Option<Outcome<Value>> {
        let two = |work: fn(f64, f64) -> f64| {
            let (a, b) = (self.number(0)?, self.number(1)?);
            Ok(Value::number(work(a, b)))
        };
        let one = |work: fn(f64) -> f64| match self.value(0) {
            Value::Nothing => Ok(Value::Nothing),
            value => Ok(Value::number(work(value.as_number(self.place)?))),
        };
        Some(match self.name {
            "add" => two(|a, b| a + b),
            "subtract" => two(|a, b| a - b),
            "multiply" => two(|a, b| a * b),
            "divide" => two(|a, b| a / b),
            "mod" => two(|a, b| a % b),
            "pow" => two(f64::powf),
            "abs" => one(f64::abs),
            "ceil" => one(f64::ceil),
            "floor" => one(f64::floor),
            "sqrt" => one(f64::sqrt),
            "cbrt" => one(f64::cbrt),
            "exp" => one(f64::exp),
            "ln" => one(f64::ln),
            "log10" => one(f64::log10),
            "log2" => one(f64::log2),
            "sign" => one(|n| if n == 0.0 { 0.0 } else { n.signum() }),
            "pi" => Ok(Value::Number(std::f64::consts::PI)),
            "e" => Ok(Value::Number(std::f64::consts::E)),
            "round" => match self.value(0) {
                Value::Nothing => Ok(Value::Nothing),
                _ => self.number(0).and_then(|value| {
                    let places = self.number(1)?;
                    Ok(Value::number(round_to(value, places)))
                }),
            },
            "min" | "max" | "sum" | "mean" | "median" => {
                self.all_numbers().map(|all| summary(self.name, all))
            }
            "formatNumber" => self.written_number(),
            _ => return None,
        })
    }

    fn all_numbers(&self) -> Outcome<Vec<f64>> {
        self.values
            .iter()
            .flat_map(|value| value.clone().into_items())
            .filter(|item| *item != Value::Nothing)
            .map(|item| item.as_number(self.place))
            .collect()
    }

    fn written_number(&self) -> Outcome<Value> {
        if *self.value(0) == Value::Nothing {
            return Ok(Value::text(""));
        }
        let (value, style, places) = (self.number(0)?, self.text(1), self.places(2)?);
        let written = match style.trim().to_lowercase().as_str() {
            "commas" => with_commas(value, places),
            "percent" => percent(value, places),
            "humanize" => compact(value, places),
            currency => money(value, currency, places).ok_or_else(|| {
                self.fault(format!(
                    "{style:?} is not a number format: use \"commas\", \"percent\", \"humanize\" \
                     or a currency such as \"usd\""
                ))
            })?,
        };
        Ok(Value::Text(written))
    }

    fn date_call(&self) -> Option<Outcome<Value>> {
        let clock = self.runner.clock;
        let part = |read: fn(&crate::time::Parts) -> f64| {
            Ok(self
                .date(0)?
                .and_then(|date| clock.parts(date.start))
                .map_or(Value::Nothing, |parts| Value::Number(read(&parts))))
        };
        let changed = |work: &dyn Fn(DateValue) -> DateValue| {
            Ok(self
                .date(0)?
                .map_or(Value::Nothing, |date| Value::Date(work(date))))
        };
        Some(match self.name {
            "now" => Ok(Value::Date(DateValue::single(clock.now, true))),
            "today" => Ok(Value::Date(DateValue::single(clock.today(), false))),
            "timestamp" => self
                .date(0)
                .map(|date| date.map_or(Value::Nothing, |date| Value::Number(date.start.0 as f64))),
            "fromTimestamp" => match self.value(0) {
                Value::Nothing => Ok(Value::Nothing),
                _ => self
                    .number(0)
                    .map(|number| Value::Date(DateValue::single(Moment(number as i64), true))),
            },
            "minute" => part(crate::time::Parts::minute),
            "hour" => part(crate::time::Parts::hour),
            "day" => part(crate::time::Parts::weekday),
            "date" => part(crate::time::Parts::day),
            "week" => part(crate::time::Parts::week),
            "month" => part(crate::time::Parts::month),
            "year" => part(crate::time::Parts::year),
            "dateAdd" => self.shifted(1.0),
            "dateSubtract" => self.shifted(-1.0),
            "dateBetween" => self.between(),
            "dateRange" => self.range(),
            "dateStart" => changed(&|date| DateValue { end: None, ..date }),
            "dateEnd" => changed(&|date| DateValue {
                start: date.end.unwrap_or(date.start),
                end: None,
                ..date
            }),
            "parseDate" => Ok(clock
                .read(&self.text(0))
                .map_or(Value::Nothing, Value::Date)),
            "formatDate" => self.date(0).map(|date| {
                let written = date.map(|date| clock.write(date.start, &self.text(1)));
                Value::Text(written.unwrap_or_default())
            }),
            _ => return None,
        })
    }

    fn unit(&self, index: usize) -> Outcome<Unit> {
        let name = self.text(index);
        Unit::named(&name).ok_or_else(|| {
            self.fault(format!(
                "{name:?} is not a unit of time: use years, quarters, months, weeks, days, \
                 hours or minutes"
            ))
        })
    }

    fn shifted(&self, direction: f64) -> Outcome<Value> {
        let Some(date) = self.date(0)? else {
            return Ok(Value::Nothing);
        };
        let (amount, unit) = (self.number(1)? * direction, self.unit(2)?);
        let shift = |moment| self.runner.clock.shift(moment, amount, unit);
        let Some(start) = shift(date.start) else {
            return Ok(Value::Nothing);
        };
        Ok(Value::Date(DateValue {
            start,
            end: date.end.and_then(shift),
            with_time: date.with_time || unit.is_part_of_a_day(),
        }))
    }

    fn between(&self) -> Outcome<Value> {
        let (Some(later), Some(earlier)) = (self.date(0)?, self.date(1)?) else {
            return Ok(Value::Nothing);
        };
        let clock = self.runner.clock;
        let from = |date: DateValue| {
            if date.with_time {
                date.start
            } else {
                clock.start_of_day(date.start)
            }
        };
        let unit = self.unit(2)?;
        Ok(clock
            .between(from(later), from(earlier), unit)
            .map_or(Value::Nothing, Value::number))
    }

    fn range(&self) -> Outcome<Value> {
        let Some(start) = self.date(0)? else {
            return Ok(Value::Nothing);
        };
        let end = self.date(1)?;
        Ok(Value::Date(DateValue {
            start: start.start,
            end: end.map(|end| end.start),
            with_time: start.with_time || end.is_some_and(|end| end.with_time),
        }))
    }

    fn list_call(&self) -> Option<Outcome<Value>> {
        let list = |items: Vec<Value>| Ok(Value::List(items));
        Some(match self.name {
            "at" => self.number(1).map(|index| {
                let items = self.items(0);
                position(index, items.len())
                    .and_then(|at| items.get(at).cloned())
                    .unwrap_or(Value::Nothing)
            }),
            "first" => Ok(self.items(0).into_iter().next().unwrap_or(Value::Nothing)),
            "last" => Ok(self.items(0).pop().unwrap_or(Value::Nothing)),
            "slice" => self.slice(),
            "concat" => list(
                self.values
                    .iter()
                    .flat_map(|value| value.clone().into_items())
                    .collect(),
            ),
            "sort" => list(self.sorted()),
            "reverse" => list(self.items(0).into_iter().rev().collect()),
            "unique" => self.unique(),
            "includes" => Ok(Value::Boolean(
                self.items(0)
                    .iter()
                    .any(|item| same(item, self.value(1), self.runner.clock)),
            )),
            "flat" => list(
                self.items(0)
                    .into_iter()
                    .flat_map(Value::into_items)
                    .collect(),
            ),
            _ => return None,
        })
    }

    fn slice(&self) -> Outcome<Value> {
        let items = self.items(0);
        let edge = |index: f64| {
            let index = index.trunc();
            let length = items.len() as f64;
            let from_start = if index < 0.0 { length + index } else { index };
            from_start.clamp(0.0, length) as usize
        };
        let from = edge(self.number(1)?);
        let to = if self.values.len() > 2 {
            edge(self.number(2)?)
        } else {
            items.len()
        };
        Ok(Value::List(
            items.get(from..to).map(<[_]>::to_vec).unwrap_or_default(),
        ))
    }

    fn unique(&self) -> Outcome<Value> {
        let mut kept: Vec<Value> = Vec::new();
        for item in self.items(0) {
            self.runner.charge(kept.len() * item.weight(), self.place)?;
            if !kept.iter().any(|seen| same(seen, &item, self.runner.clock)) {
                kept.push(item);
            }
        }
        Ok(Value::List(kept))
    }

    fn sorted(&self) -> Vec<Value> {
        let mut items: Vec<(Rank, Value)> = self
            .items(0)
            .into_iter()
            .map(|item| (self.rank(&item), item))
            .collect();
        items.sort_by(|(a, _), (b, _)| a.compare(b));
        items.into_iter().map(|(_, item)| item).collect()
    }

    fn rank(&self, value: &Value) -> Rank {
        match value {
            Value::Nothing => Rank::First,
            Value::Number(number) => Rank::Number(*number),
            Value::Boolean(flag) => Rank::Number(f64::from(u8::from(*flag))),
            Value::Date(date) => Rank::Number(date.start.0 as f64),
            other => Rank::Text(other.as_text(self.runner.clock).into_owned()),
        }
    }
}

enum Rank {
    First,
    Number(f64),
    Text(String),
}

impl Rank {
    fn compare(&self, other: &Rank) -> Ordering {
        let group = |rank: &Rank| match rank {
            Rank::First => 0,
            Rank::Number(_) => 1,
            Rank::Text(_) => 2,
        };
        match (self, other) {
            (Rank::Number(a), Rank::Number(b)) => a.total_cmp(b),
            (Rank::Text(a), Rank::Text(b)) => compare_for_sort(a, b),
            _ => group(self).cmp(&group(other)),
        }
    }
}

fn position(index: f64, length: usize) -> Option<usize> {
    let index = index.trunc();
    let at = if index < 0.0 {
        index + length as f64
    } else {
        index
    };
    (at >= 0.0).then_some(at as usize)
}

fn summary(name: &str, mut numbers: Vec<f64>) -> Value {
    let total: f64 = numbers.iter().sum();
    if name == "sum" {
        return Value::number(total + 0.0);
    }
    if numbers.is_empty() {
        return Value::Nothing;
    }
    numbers.sort_by(f64::total_cmp);
    let count = numbers.len();
    Value::number(match name {
        "min" => numbers[0],
        "max" => numbers[count - 1],
        "mean" => total / count as f64,
        _ if count % 2 == 1 => numbers[count / 2],
        _ => (numbers[count / 2 - 1] + numbers[count / 2]) / 2.0,
    })
}

fn with_ascii_classes(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut letters = pattern.chars();
    let mut in_set = false;
    while let Some(c) = letters.next() {
        match c {
            '\\' => match (letters.next(), in_set) {
                (Some('d'), true) => out.push_str("0-9"),
                (Some('w'), true) => out.push_str("0-9A-Za-z_"),
                (Some('d'), false) => out.push_str("[0-9]"),
                (Some('w'), false) => out.push_str("[0-9A-Za-z_]"),
                (Some('D'), _) => out.push_str("[^0-9]"),
                (Some('W'), _) => out.push_str("[^0-9A-Za-z_]"),
                (Some('b'), false) => out.push_str(r"(?-u:\b)"),
                (Some('/'), _) => out.push('/'),
                (Some(other), _) => out.extend(['\\', other]),
                (None, _) => out.push('\\'),
            },
            '[' if in_set => out.push_str(r"\["),
            '[' => {
                in_set = true;
                out.push('[');
            }
            ']' => {
                in_set = false;
                out.push(']');
            }
            '&' | '~' if in_set => out.extend(['\\', c]),
            other => out.push(other),
        }
    }
    out
}

fn fill_replacement(out: &mut String, replacement: &str, found: &Captures, text: &str) {
    let group = |index: usize| found.get(index).map_or("", |m| m.as_str());
    let whole = found.get(0).map_or(0..0, |m| m.range());
    let mut rest = replacement;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let digits = rest.bytes().take(2).take_while(u8::is_ascii_digit).count();
        let numbered = (1..=digits).rev().find_map(|length| {
            let index: usize = rest[..length].parse().ok()?;
            (1..found.len()).contains(&index).then_some((index, length))
        });
        let named = rest
            .strip_prefix('<')
            .and_then(|rest| rest.split_once('>'))
            .map(|(name, _)| name);
        if let Some((index, length)) = numbered {
            out.push_str(group(index));
            rest = &rest[length..];
        } else if let Some(name) = named {
            out.push_str(found.name(name).map_or("", |m| m.as_str()));
            rest = &rest[name.len() + 2..];
        } else {
            let piece = match rest.chars().next() {
                Some('$') => "$",
                Some('&') => &text[whole.clone()],
                Some('`') => &text[..whole.start],
                Some('\'') => &text[whole.end..],
                _ => {
                    out.push('$');
                    continue;
                }
            };
            out.push_str(piece);
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
}
