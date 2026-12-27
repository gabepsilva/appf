use appf_core::collab_edit::*;
use appf_core::collab_fields::DatabaseField;
use appf_core::collab_views::{is_filter_group, joins_by_or};
use appf_core::output::term_safe_line;
use appf_core::{Ctx, Error, Result};
use appf_formula::{
    names_a_day_that_does_not_exist, names_a_time_zone, Clock, DateValue, Kind, Moment, Unit,
};
use serde_json::{json, Value};

use crate::book::{result_kind, Answer, Meaning};
use crate::cells::milliseconds;
use crate::held::{moment, select_options};
use crate::links::ids_named;
use crate::values::{number_in, text_in};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Text,
    Number,
    Check,
    Checklist,
    Select,
    Person,
    Relation,
    Media,
    Date,
}

const EARLIEST: i64 = 8;
const LATEST: i64 = 9;
const DATE_RANGE: i64 = 10;

pub fn family_of(fields: &[DatabaseField], field: &DatabaseField) -> Family {
    match field.field_type {
        FIELD_TYPE_NUMBER | FIELD_TYPE_TIME => Family::Number,
        FIELD_TYPE_CHECKBOX => Family::Check,
        FIELD_TYPE_CHECKLIST => Family::Checklist,
        FIELD_TYPE_SINGLE_SELECT | FIELD_TYPE_MULTI_SELECT => Family::Select,
        FIELD_TYPE_PERSON | FIELD_TYPE_CREATED_BY | FIELD_TYPE_LAST_EDITED_BY => Family::Person,
        FIELD_TYPE_RELATION => Family::Relation,
        FIELD_TYPE_MEDIA => Family::Media,
        FIELD_TYPE_DATE_TIME | FIELD_TYPE_CREATED_TIME | FIELD_TYPE_LAST_EDITED_TIME => {
            Family::Date
        }
        FIELD_TYPE_FORMULA => match result_kind(fields, &field.id) {
            Some(Kind::Number) => Family::Number,
            Some(Kind::Boolean) => Family::Check,
            Some(Kind::Date) => Family::Date,
            _ => Family::Text,
        },
        FIELD_TYPE_ROLLUP => {
            let shows_a_list = matches!(number_in(&field.option, "show_as"), Some(1 | 2));
            match number_in(&field.option, "calculation_type") {
                _ if shows_a_list => Family::Text,
                Some(EARLIEST | LATEST | DATE_RANGE) => Family::Date,
                _ => Family::Number,
            }
        }
        _ => Family::Text,
    }
}

impl Family {
    pub fn field_type(self) -> i64 {
        match self {
            Family::Text => FIELD_TYPE_RICH_TEXT,
            Family::Number => FIELD_TYPE_NUMBER,
            Family::Check => FIELD_TYPE_CHECKBOX,
            Family::Checklist => FIELD_TYPE_CHECKLIST,
            Family::Select => FIELD_TYPE_SINGLE_SELECT,
            Family::Person => FIELD_TYPE_PERSON,
            Family::Relation => FIELD_TYPE_RELATION,
            Family::Media => FIELD_TYPE_MEDIA,
            Family::Date => FIELD_TYPE_DATE_TIME,
        }
    }

    fn conditions(self) -> &'static [(Op, i64)] {
        match self {
            Family::Text => &[
                (Op::Is, 0),
                (Op::IsNot, 1),
                (Op::Contains, 2),
                (Op::Lacks, 3),
                (Op::StartsWith, 4),
                (Op::EndsWith, 5),
                (Op::Empty, 6),
                (Op::Filled, 7),
            ],
            Family::Number => &[
                (Op::Is, 0),
                (Op::IsNot, 1),
                (Op::More, 2),
                (Op::Less, 3),
                (Op::AtLeast, 4),
                (Op::AtMost, 5),
                (Op::Empty, 6),
                (Op::Filled, 7),
            ],
            Family::Check => &[(Op::Checked, 0), (Op::Unchecked, 1)],
            Family::Checklist => &[(Op::Complete, 0), (Op::Incomplete, 1)],
            Family::Select => &[
                (Op::Is, 0),
                (Op::IsNot, 1),
                (Op::Contains, 2),
                (Op::Lacks, 3),
                (Op::Empty, 4),
                (Op::Filled, 5),
            ],
            Family::Person => &[
                (Op::Contains, 0),
                (Op::Lacks, 1),
                (Op::Empty, 2),
                (Op::Filled, 3),
            ],
            Family::Relation => &[
                (Op::Empty, 0),
                (Op::Filled, 1),
                (Op::Contains, 2),
                (Op::Lacks, 3),
            ],
            Family::Media => &[(Op::Empty, 0), (Op::Filled, 1)],
            Family::Date => &[
                (Op::Is, 0),
                (Op::Before, 1),
                (Op::After, 2),
                (Op::OnOrBefore, 3),
                (Op::OnOrAfter, 4),
                (Op::Between, 5),
                (Op::Empty, 6),
                (Op::Filled, 7),
                (Op::Today, 16),
                (Op::Yesterday, 17),
                (Op::Tomorrow, 18),
                (Op::ThisWeek, 19),
                (Op::LastWeek, 20),
                (Op::NextWeek, 21),
                (Op::Within, WITHIN),
            ],
        }
    }

    fn condition(self, op: Op) -> Option<i64> {
        self.conditions()
            .iter()
            .find(|(known, _)| *known == op)
            .map(|(_, number)| *number)
    }

    fn op(self, condition: i64) -> Option<Op> {
        self.conditions()
            .iter()
            .find(|(_, number)| *number == condition)
            .map(|(op, _)| *op)
    }

    fn words(self) -> String {
        let words: Vec<&str> = self
            .conditions()
            .iter()
            .map(|(op, _)| phrase_of(self, *op))
            .collect();
        words.join(", ")
    }
}

const WITHIN: i64 = 28;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Is,
    IsNot,
    Contains,
    Lacks,
    StartsWith,
    EndsWith,
    Empty,
    Filled,
    More,
    Less,
    AtLeast,
    AtMost,
    Checked,
    Unchecked,
    Complete,
    Incomplete,
    Before,
    After,
    OnOrBefore,
    OnOrAfter,
    Between,
    Today,
    Yesterday,
    Tomorrow,
    ThisWeek,
    LastWeek,
    NextWeek,
    Within,
}

impl Op {
    fn takes_a_value(self) -> bool {
        matches!(
            self,
            Op::Is
                | Op::IsNot
                | Op::Contains
                | Op::Lacks
                | Op::StartsWith
                | Op::EndsWith
                | Op::More
                | Op::Less
                | Op::AtLeast
                | Op::AtMost
                | Op::Before
                | Op::After
                | Op::OnOrBefore
                | Op::OnOrAfter
                | Op::Between
                | Op::Within
        )
    }
}

const PHRASES: [(&str, Op); 60] = [
    ("is", Op::Is),
    ("=", Op::Is),
    ("==", Op::Is),
    ("on", Op::Is),
    ("is on", Op::Is),
    ("is not", Op::IsNot),
    ("!=", Op::IsNot),
    ("<>", Op::IsNot),
    ("contains", Op::Contains),
    ("does not contain", Op::Lacks),
    ("starts with", Op::StartsWith),
    ("ends with", Op::EndsWith),
    ("is empty", Op::Empty),
    ("is not empty", Op::Filled),
    (">", Op::More),
    ("is more than", Op::More),
    ("<", Op::Less),
    ("is less than", Op::Less),
    (">=", Op::AtLeast),
    ("is at least", Op::AtLeast),
    ("<=", Op::AtMost),
    ("is at most", Op::AtMost),
    ("is checked", Op::Checked),
    ("is unchecked", Op::Unchecked),
    ("is not checked", Op::Unchecked),
    ("is complete", Op::Complete),
    ("is incomplete", Op::Incomplete),
    ("is not complete", Op::Incomplete),
    ("before", Op::Before),
    ("is before", Op::Before),
    ("<", Op::Before),
    ("after", Op::After),
    ("is after", Op::After),
    (">", Op::After),
    ("on or before", Op::OnOrBefore),
    ("is on or before", Op::OnOrBefore),
    ("<=", Op::OnOrBefore),
    ("on or after", Op::OnOrAfter),
    ("is on or after", Op::OnOrAfter),
    (">=", Op::OnOrAfter),
    ("between", Op::Between),
    ("is between", Op::Between),
    ("is today", Op::Today),
    ("= today", Op::Today),
    ("is yesterday", Op::Yesterday),
    ("= yesterday", Op::Yesterday),
    ("is tomorrow", Op::Tomorrow),
    ("= tomorrow", Op::Tomorrow),
    ("is this week", Op::ThisWeek),
    ("is in this week", Op::ThisWeek),
    ("is last week", Op::LastWeek),
    ("is in last week", Op::LastWeek),
    ("is next week", Op::NextWeek),
    ("is in next week", Op::NextWeek),
    ("is in the", Op::Within),
    ("is in", Op::Within),
    ("in the", Op::Within),
    ("in", Op::Within),
    ("is within the", Op::Within),
    ("within the", Op::Within),
];

fn phrase_of(family: Family, op: Op) -> &'static str {
    match (family, op) {
        (Family::Number, Op::Is) => "=",
        (Family::Number, Op::IsNot) => "!=",
        (Family::Date, Op::Is) => "on",
        _ => PHRASES
            .iter()
            .find(|(_, known)| *known == op)
            .map_or("?", |(phrase, _)| *phrase),
    }
}

fn without_prefix<'t>(text: &'t str, prefix: &str) -> Option<&'t str> {
    let mut left = text.chars();
    for wanted in prefix.chars() {
        let found = left.next()?;
        if !found.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
    }
    Some(left.as_str())
}

fn is_sign(c: char) -> bool {
    matches!(c, '=' | '<' | '>' | '!')
}

fn ends_a_word(rest: &str) -> bool {
    rest.chars()
        .next()
        .is_none_or(|c| c.is_whitespace() || is_sign(c))
}

fn unquoted(text: &str) -> &str {
    let text = text.trim();
    ['"', '\'']
        .iter()
        .find_map(|mark| text.strip_prefix(*mark)?.strip_suffix(*mark))
        .unwrap_or(text)
}

pub fn fields_at_the_start<'f, 't>(
    fields: &'f [DatabaseField],
    text: &'t str,
) -> Vec<(&'f DatabaseField, &'t str)> {
    let text = text.trim();
    for mark in ['"', '\''] {
        if let Some((name, rest)) = text.strip_prefix(mark).and_then(|t| t.split_once(mark)) {
            let named: Vec<_> = fields
                .iter()
                .filter(|field| {
                    field.name.trim().to_lowercase() == name.trim().to_lowercase()
                        || field.id == name
                })
                .map(|field| (field, rest))
                .collect();
            if !named.is_empty() {
                return named;
            }
        }
    }
    let mut found: Vec<(usize, &DatabaseField, &str)> = Vec::new();
    for field in fields {
        for name in [field.name.trim(), field.id.as_str()] {
            if name.is_empty() {
                continue;
            }
            if let Some(rest) = without_prefix(text, name).filter(|rest| ends_a_word(rest)) {
                found.push((name.chars().count(), field, rest));
                break;
            }
        }
    }
    found.sort_by_key(|(length, _, _)| std::cmp::Reverse(*length));
    found
        .into_iter()
        .map(|(_, field, rest)| (field, rest))
        .collect()
}

pub fn no_such_field(fields: &[DatabaseField], text: &str) -> Error {
    let names: Vec<String> = fields
        .iter()
        .map(|field| format!("{:?}", field.name))
        .collect();
    Error::Validation(format!(
        "{text:?} does not start with the name of a field (fields: {}).",
        names.join(", ")
    ))
}

pub fn refuse_two_with_one_name(found: &[(&DatabaseField, &str)]) -> Result<()> {
    let [(first, rest), (second, other), ..] = found else {
        return Ok(());
    };
    if rest != other || first.name.trim().to_lowercase() != second.name.trim().to_lowercase() {
        return Ok(());
    }
    Err(Error::Validation(format!(
        "More than one field is named {:?}. Give the field id instead: {} or {}.",
        first.name, first.id, second.id
    )))
}

struct Given<'f> {
    field: &'f DatabaseField,
    family: Family,
    op: Op,
    of_the_end: bool,
    value: String,
}

fn read_op(family: Family, text: &str) -> Option<(Op, &str)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut best: Option<(usize, Op, &str)> = None;
    for (phrase, op) in PHRASES {
        if family.condition(op).is_none() {
            continue;
        }
        let Some(rest) = after_phrase(text, phrase) else {
            continue;
        };
        if !op.takes_a_value() && !rest.trim().is_empty() {
            continue;
        }
        let length = phrase.len();
        if best.is_none_or(|(longest, _, _)| length > longest) {
            best = Some((length, op, rest));
        }
    }
    if best.is_none() && words.is_empty() {
        return None;
    }
    best.map(|(_, op, rest)| (op, rest))
}

fn read_op_of_options(holds_several: bool, text: &str) -> Option<(Op, &str)> {
    let (any, none) = if holds_several {
        (Op::Contains, Op::Lacks)
    } else {
        (Op::Is, Op::IsNot)
    };
    after_phrase(text, "is not any of")
        .map(|value| (none, value))
        .or_else(|| after_phrase(text, "is any of").map(|value| (any, value)))
        .or_else(|| read_op(Family::Select, text))
}

fn after_phrase<'t>(text: &'t str, phrase: &str) -> Option<&'t str> {
    let mut left = text.trim_start();
    for word in phrase.split(' ') {
        left = without_prefix(left.trim_start(), word)?;
        let is_a_sign = word.chars().all(is_sign);
        let goes_on = if is_a_sign {
            left.starts_with(is_sign)
        } else {
            !ends_a_word(left)
        };
        if goes_on {
            return None;
        }
    }
    Some(left)
}

fn read<'f>(fields: &'f [DatabaseField], text: &str) -> Result<Given<'f>> {
    let found = fields_at_the_start(fields, text);
    refuse_two_with_one_name(&found)?;
    let Some((first, _)) = found.first() else {
        return Err(no_such_field(fields, text));
    };
    for (field, rest) in &found {
        let family = family_of(fields, field);
        let of_the_end = family == Family::Date && after_phrase(rest, "end").is_some();
        let rest = if of_the_end {
            after_phrase(rest, "end").unwrap_or(rest)
        } else {
            rest
        };
        if family == Family::Check {
            if let Some(op) = tick_in(rest) {
                return Ok(Given {
                    field,
                    family,
                    op,
                    of_the_end,
                    value: String::new(),
                });
            }
        }
        let single_user = matches!(
            field.field_type,
            FIELD_TYPE_CREATED_BY | FIELD_TYPE_LAST_EDITED_BY
        );
        let read = if single_user {
            read_op(Family::Select, rest).map(|(op, value)| match op {
                Op::Is => (Op::Contains, value),
                Op::IsNot => (Op::Lacks, value),
                op => (op, value),
            })
        } else if family == Family::Select {
            read_op_of_options(field.field_type == FIELD_TYPE_MULTI_SELECT, rest)
        } else {
            read_op(family, rest)
        };
        let Some((op, value)) = read else { continue };
        let value = unquoted(value).to_string();
        if op.takes_a_value() && value.is_empty() {
            return Err(Error::Validation(format!(
                "The filter {text:?} has no value. To find empty cells, write '{} is empty'.",
                field.name
            )));
        }
        return Ok(Given {
            field,
            family,
            op,
            of_the_end,
            value,
        });
    }
    Err(Error::Validation(format!(
        "The filter {text:?} has no condition that fits field {:?}. Use one of: {}.",
        first.name,
        family_of(fields, first).words()
    )))
}

fn tick_in(text: &str) -> Option<Op> {
    let (turned, value) = match (after_phrase(text, "is not"), after_phrase(text, "is")) {
        (Some(value), _) => (true, value),
        (None, Some(value)) => (false, value),
        (None, None) => match (after_phrase(text, "="), after_phrase(text, "!=")) {
            (Some(value), _) => (false, value),
            (None, Some(value)) => (true, value),
            (None, None) => return None,
        },
    };
    let ticked = match unquoted(value).to_lowercase().as_str() {
        "true" | "yes" | "checked" => true,
        "false" | "no" | "unchecked" => false,
        _ => return None,
    };
    Some(if ticked != turned {
        Op::Checked
    } else {
        Op::Unchecked
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub field_id: String,
    pub family: Family,
    pub number: i64,
    pub content: String,
    pub hangs_on_today: bool,
}

const END_OF_A_DATE: i64 = 8;
const END_OF_A_NAMED_DAY: i64 = 6;

fn number_of(family: Family, op: Op, of_the_end: bool) -> i64 {
    let number = family.condition(op).unwrap_or_default();
    match number {
        _ if !of_the_end => number,
        0..=7 => number + END_OF_A_DATE,
        WITHIN => WITHIN + 1,
        _ => number + END_OF_A_NAMED_DAY,
    }
}

fn start_and_side(number: i64) -> (i64, bool) {
    match number {
        8..=15 => (number - END_OF_A_DATE, true),
        22..=27 => (number - END_OF_A_NAMED_DAY, true),
        29 => (WITHIN, true),
        _ => (number, false),
    }
}

fn day_in(clock: &Clock, text: &str) -> Result<(Moment, bool)> {
    let named = match text.trim().to_lowercase().as_str() {
        "today" => Some(0.0),
        "yesterday" => Some(-1.0),
        "tomorrow" => Some(1.0),
        _ => None,
    };
    if let Some(days) = named {
        let day = clock.shift(clock.today(), days, Unit::Day);
        return Ok((day.unwrap_or_else(|| clock.today()), true));
    }
    if names_a_time_zone(text) {
        return Err(Error::Validation(format!(
            "{text:?} names a time zone. A date filter asks about a day, as this computer counts it: \
             write the date without a zone, such as 2026-12-24."
        )));
    }
    if names_a_day_that_does_not_exist(text) {
        return Err(Error::Validation(format!(
            "{text:?} is not a date: that day does not exist."
        )));
    }
    clock
        .read(text)
        .map(|date| (clock.start_of_day(date.start), false))
        .ok_or_else(|| {
            Error::Validation(format!(
                "{text:?} is not a date. Use a date such as 2026-12-24, or today, yesterday or tomorrow."
            ))
        })
}

fn span_in(text: &str) -> Result<Value> {
    let refuse = || {
        Error::Validation(format!(
            "{text:?} is not a span of time. Use 'past 7 days', 'next 2 weeks' or 'this month'."
        ))
    };
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (direction, amount, unit) = match words.as_slice() {
        [direction, unit] => (*direction, 1, *unit),
        [direction, amount, unit] => (*direction, amount.parse().map_err(|_| refuse())?, *unit),
        _ => return Err(refuse()),
    };
    let direction = match direction {
        "past" | "last" => "past",
        "next" => "next",
        "this" if amount == 1 => "this",
        _ => return Err(refuse()),
    };
    let unit = match unit.strip_suffix('s').unwrap_or(unit) {
        unit @ ("day" | "week" | "month" | "year") => unit,
        _ => return Err(refuse()),
    };
    if !(1..=9999).contains(&amount) {
        return Err(refuse());
    }
    Ok(json!({"relative_direction": direction, "relative_amount": amount, "relative_unit": unit}))
}

async fn content_of(
    ctx: &Ctx,
    ws: &str,
    given: &Given<'_>,
    clock: &Clock,
) -> Result<(String, bool)> {
    let value = given.value.as_str();
    if !given.op.takes_a_value() {
        return Ok((String::new(), false));
    }
    let field = given.field;
    let content = match given.family {
        Family::Text => value.to_string(),
        Family::Number if field.field_type == FIELD_TYPE_TIME => milliseconds(value)
            .ok_or_else(|| {
                Error::Validation(format!(
                    "Field {:?} holds a length of time: use 1h30m, 45m or 08:30, not {value:?}.",
                    field.name
                ))
            })?
            .to_string(),
        Family::Number => {
            let number: Option<f64> = value.parse().ok().filter(|n: &f64| n.is_finite());
            if number.is_none() {
                return Err(Error::Validation(format!(
                    "Field {:?} holds numbers: use digits such as 42 or -3.5, not {value:?}.",
                    field.name
                )));
            }
            value.to_string()
        }
        Family::Select => {
            let options = select_options(&field.option);
            let is_known = |name: &str| options.iter().any(|option| option.is_called(name));
            let names = crate::links::names_in(value, is_known)?;
            let ids = names
                .iter()
                .map(|name| {
                    options
                        .iter()
                        .find(|option| option.is_called(name))
                        .map(|option| option.id.clone())
                        .ok_or_else(|| {
                            let known: Vec<String> = options
                                .iter()
                                .map(|option| format!("{:?}", option.name))
                                .collect();
                            Error::Validation(format!(
                                "Field {:?} has no option {name:?} (options: {}).",
                                field.name,
                                known.join(", ")
                            ))
                        })
                })
                .collect::<Result<Vec<String>>>()?;
            ids.join(",")
        }
        Family::Person | Family::Relation => {
            json!(ids_named(ctx, ws, field, value).await?).to_string()
        }
        Family::Date if given.op == Op::Within => return Ok((span_in(value)?.to_string(), true)),
        Family::Date if given.op == Op::Between => {
            let (from, to) = value
                .split_once(" and ")
                .or_else(|| value.split_once(".."))
                .ok_or_else(|| {
                    Error::Validation(format!(
                        "{value:?} does not name two dates. Write 'between 2026-12-01 and 2026-12-24'."
                    ))
                })?;
            let ((from, first), (to, second)) = (day_in(clock, from)?, day_in(clock, to)?);
            let content = json!({"start": from.seconds(), "end": to.seconds()});
            return Ok((content.to_string(), first || second));
        }
        Family::Date => {
            let (day, hangs_on_today) = day_in(clock, value)?;
            let content = json!({"timestamp": day.seconds()}).to_string();
            return Ok((content, hangs_on_today));
        }
        Family::Check | Family::Checklist | Family::Media => String::new(),
    };
    Ok((content, false))
}

pub async fn condition_in(
    ctx: &Ctx,
    ws: &str,
    fields: &[DatabaseField],
    clock: &Clock,
    text: &str,
) -> Result<Condition> {
    let given = read(fields, text)?;
    let (content, hangs_on_today) = content_of(ctx, ws, &given, clock).await?;
    Ok(Condition {
        field_id: given.field.id.clone(),
        family: given.family,
        number: number_of(given.family, given.op, given.of_the_end),
        content,
        hangs_on_today,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Rule {
    All(Vec<Rule>),
    Any(Vec<Rule>),
    One(Condition),
}

fn is_by_related_cells(filter: &Value) -> bool {
    filter.get("rollup_meta").is_some_and(|meta| {
        let text = meta
            .as_str()
            .map_or_else(|| meta.to_string(), str::to_string);
        text.contains("rollup_filter_mode")
    })
}

pub fn stored_condition(fields: &[DatabaseField], filter: &Value) -> Result<Option<Condition>> {
    let field_id = text_in(filter, "field_id");
    let Some(field) = fields.iter().find(|field| field.id == field_id) else {
        return Ok(None);
    };
    if field.field_type == FIELD_TYPE_ROLLUP && is_by_related_cells(filter) {
        return Err(Error::Validation(format!(
            "The filter on rollup field {:?} looks at each linked cell. appf cannot work that out; \
             use --filter in place of --as-view.",
            field.name
        )));
    }
    Ok(Some(Condition {
        field_id: field_id.to_string(),
        family: family_of(fields, field),
        number: number_in(filter, "condition").unwrap_or(0),
        content: text_in(filter, "content").to_string(),
        hangs_on_today: false,
    }))
}

pub fn stored_rules(fields: &[DatabaseField], filters: &[Value]) -> Result<Vec<Rule>> {
    let mut rules = Vec::new();
    for filter in filters {
        if is_filter_group(filter) {
            let children = filter.get("children").and_then(Value::as_array);
            let children = stored_rules(fields, children.map_or(&[], Vec::as_slice))?;
            rules.push(if joins_by_or(filter) {
                Rule::Any(children)
            } else {
                Rule::All(children)
            });
        } else if let Some(condition) = stored_condition(fields, filter)? {
            rules.push(Rule::One(condition));
        }
    }
    Ok(rules)
}

#[derive(Debug, Clone, PartialEq)]
enum Wanted {
    Blank(bool),
    BlankEnd(bool),
    Text(Op, String),
    Number(Op, f64),
    Tick(bool),
    Done(bool),
    OnlyOf(Vec<String>, bool),
    AnyOf(Vec<String>),
    AllOf(Vec<String>),
    NoneOf(Vec<String>),
    Days {
        of_the_end: bool,
        or_of_the_start: bool,
        from: Option<Moment>,
        to: Option<Moment>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Test {
    All(Vec<Test>),
    Any(Vec<Test>),
    One {
        field_id: String,
        wanted: WantedCell,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct WantedCell(Wanted);

fn ids_in(content: &str) -> Option<Vec<String>> {
    serde_json::from_str::<Vec<String>>(content.trim()).ok()
}

fn days_of(clock: &Clock, number: i64, content: &str) -> Option<(Option<Moment>, Option<Moment>)> {
    let today = clock.today();
    let plus = |day: Moment, days: f64| clock.shift(day, days, Unit::Day);
    let monday = || {
        let weekday = clock.parts(today)?.weekday();
        plus(today, 1.0 - weekday)
    };
    let data: Value = serde_json::from_str(content).unwrap_or(Value::Null);
    let named = match number {
        16 => Some(0.0),
        17 => Some(-1.0),
        18 => Some(1.0),
        0..=4 => match text_in(&data, "relative_date") {
            "today" => Some(0.0),
            "yesterday" => Some(-1.0),
            "tomorrow" => Some(1.0),
            _ => None,
        },
        _ => None,
    };
    let day = match named {
        Some(days) => plus(today, days),
        None => data
            .get("timestamp")
            .and_then(moment)
            .map(|at| clock.start_of_day(at)),
    };
    let week = |days: f64| {
        let monday = plus(monday()?, days)?;
        Some((Some(monday), Some(plus(monday, 6.0)?)))
    };
    match number {
        0 | 16..=18 => day.map(|day| (Some(day), Some(day))),
        1 => Some((None, Some(plus(day?, -1.0)?))),
        2 => Some((Some(plus(day?, 1.0)?), None)),
        3 => Some((None, Some(day?))),
        4 => Some((Some(day?), None)),
        5 => {
            let bound = |key: &str| {
                data.get(key)
                    .and_then(moment)
                    .map(|at| clock.start_of_day(at))
            };
            Some((Some(bound("start")?), Some(bound("end")?)))
        }
        19 => week(0.0),
        20 => week(-7.0),
        21 => week(7.0),
        WITHIN => span_of(clock, &data, today, week(0.0)?),
        _ => None,
    }
}

fn span_of(
    clock: &Clock,
    data: &Value,
    today: Moment,
    this_week: (Option<Moment>, Option<Moment>),
) -> Option<(Option<Moment>, Option<Moment>)> {
    let amount = data
        .get("relative_amount")
        .and_then(Value::as_f64)
        .map_or(1.0, |amount| amount.floor().clamp(1.0, 9999.0));
    let unit = Unit::named(text_in(data, "relative_unit")).unwrap_or(Unit::Week);
    match text_in(data, "relative_direction") {
        "past" => Some((Some(clock.shift(today, -amount, unit)?), Some(today))),
        "next" => Some((Some(today), Some(clock.shift(today, amount, unit)?))),
        _ => {
            let parts = clock.parts(today)?;
            let first = match unit {
                Unit::Day => return Some((Some(today), Some(today))),
                Unit::Month => clock.shift(today, 1.0 - parts.day(), Unit::Day)?,
                Unit::Year => {
                    let month = clock.shift(today, 1.0 - parts.day(), Unit::Day)?;
                    clock.shift(month, 1.0 - parts.month(), Unit::Month)?
                }
                _ => return Some(this_week),
            };
            let last = clock.shift(clock.shift(first, 1.0, unit)?, -1.0, Unit::Day)?;
            Some((Some(first), Some(last)))
        }
    }
}

impl Condition {
    fn wanted(&self, clock: &Clock) -> Option<Wanted> {
        let content = self.content.as_str();
        if self.family == Family::Date {
            let (number, of_the_end) = start_and_side(self.number);
            return match number {
                6 | 7 if of_the_end => Some(Wanted::BlankEnd(number == 6)),
                6 | 7 => Some(Wanted::Blank(number == 6)),
                _ => days_of(clock, number, content).map(|(from, to)| Wanted::Days {
                    of_the_end,
                    or_of_the_start: number >= 16,
                    from,
                    to,
                }),
            };
        }
        if self.family == Family::Relation && self.number > 1 {
            return match (ids_in(content), self.number) {
                (_, 6) => Some(Wanted::Blank(true)),
                (_, 7) => Some(Wanted::Blank(false)),
                (Some(ids), _) if ids.is_empty() => None,
                (Some(ids), 2) => Some(Wanted::AnyOf(ids)),
                (Some(ids), 3) => Some(Wanted::NoneOf(ids)),
                _ if content.trim().is_empty() => None,
                _ => Some(Wanted::Text(
                    Family::Text.op(self.number)?,
                    content.to_lowercase(),
                )),
            };
        }
        let op = self.family.op(self.number)?;
        Some(match op {
            Op::Empty => Wanted::Blank(true),
            Op::Filled => Wanted::Blank(false),
            Op::Checked => Wanted::Tick(true),
            Op::Unchecked => Wanted::Tick(false),
            Op::Complete => Wanted::Done(true),
            Op::Incomplete => Wanted::Done(false),
            _ => match self.family {
                Family::Text if content.is_empty() => return None,
                Family::Text => Wanted::Text(op, content.to_lowercase()),
                Family::Number if content.trim().is_empty() => return None,
                Family::Number => Wanted::Number(op, content.trim().parse().unwrap_or(f64::NAN)),
                Family::Person => {
                    let ids = ids_in(content).filter(|ids| !ids.is_empty())?;
                    if op == Op::Lacks {
                        Wanted::NoneOf(ids)
                    } else {
                        Wanted::AllOf(ids)
                    }
                }
                Family::Select => {
                    let ids: Vec<String> = content
                        .split(',')
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_string)
                        .collect();
                    match op {
                        _ if ids.is_empty() => return None,
                        Op::Is => Wanted::OnlyOf(ids, true),
                        Op::IsNot => Wanted::OnlyOf(ids, false),
                        Op::Lacks => Wanted::NoneOf(ids),
                        _ => Wanted::AnyOf(ids),
                    }
                }
                _ => return None,
            },
        })
    }

    pub fn test(&self, clock: &Clock) -> Option<Test> {
        Some(Test::One {
            field_id: self.field_id.clone(),
            wanted: WantedCell(self.wanted(clock)?),
        })
    }
}

impl Rule {
    pub fn test(&self, clock: &Clock) -> Option<Test> {
        let all = |rules: &[Rule]| {
            let tests: Vec<Test> = rules.iter().filter_map(|rule| rule.test(clock)).collect();
            (!tests.is_empty()).then_some(tests)
        };
        match self {
            Rule::All(rules) => all(rules).map(Test::All),
            Rule::Any(rules) => all(rules).map(Test::Any),
            Rule::One(condition) => condition.test(clock),
        }
    }
}

impl Test {
    pub fn fits(&self, clock: &Clock, answer: &dyn Fn(&str) -> Answer) -> bool {
        match self {
            Test::All(tests) => tests.iter().all(|test| test.fits(clock, answer)),
            Test::Any(tests) => tests.iter().any(|test| test.fits(clock, answer)),
            Test::One { field_id, wanted } => wanted.0.fits(clock, &answer(field_id)),
        }
    }

    pub fn field_ids(&self) -> Vec<String> {
        match self {
            Test::All(tests) | Test::Any(tests) => tests.iter().flat_map(Test::field_ids).collect(),
            Test::One { field_id, .. } => vec![field_id.clone()],
        }
    }
}

fn ids_of(answer: &Answer) -> &[String] {
    match &answer.meaning {
        Meaning::Options(ids) | Meaning::People(ids) | Meaning::Rows(ids) => ids,
        _ => &[],
    }
}

fn end_of(date: &DateValue) -> Option<Moment> {
    date.end
}

impl Wanted {
    fn fits(&self, clock: &Clock, answer: &Answer) -> bool {
        let date = match &answer.meaning {
            Meaning::Date(date) => Some(date),
            _ => None,
        };
        match self {
            Wanted::Blank(blank) => {
                let is_blank = match &answer.meaning {
                    Meaning::Options(ids) | Meaning::People(ids) | Meaning::Rows(ids) => {
                        ids.is_empty()
                    }
                    Meaning::Files(count) => *count == 0,
                    Meaning::Date(_) => false,
                    _ => answer.text.is_empty(),
                };
                is_blank == *blank
            }
            Wanted::BlankEnd(blank) => date.and_then(end_of).is_none() == *blank,
            Wanted::Text(op, wanted) => {
                let text = answer.text.to_lowercase();
                match op {
                    Op::Is => text == *wanted,
                    Op::IsNot => text != *wanted,
                    Op::Contains => text.contains(wanted),
                    Op::Lacks => !text.contains(wanted),
                    Op::StartsWith => text.starts_with(wanted),
                    Op::EndsWith => text.ends_with(wanted),
                    _ => false,
                }
            }
            Wanted::Number(op, wanted) => {
                let Meaning::Number(number) = answer.meaning else {
                    return false;
                };
                match op {
                    _ if wanted.is_nan() => false,
                    Op::Is => number == *wanted,
                    Op::IsNot => number != *wanted,
                    Op::More => number > *wanted,
                    Op::Less => number < *wanted,
                    Op::AtLeast => number >= *wanted,
                    Op::AtMost => number <= *wanted,
                    _ => false,
                }
            }
            Wanted::Tick(wanted) => (answer.meaning == Meaning::Check(true)) == *wanted,
            Wanted::Done(wanted) => (answer.meaning == Meaning::Tasks(1.0)) == *wanted,
            Wanted::OnlyOf(wanted, wants_it) => {
                let ids = ids_of(answer);
                let only = !ids.is_empty() && ids.iter().all(|id| wanted.contains(id));
                only == *wants_it
            }
            Wanted::AnyOf(wanted) => ids_of(answer).iter().any(|id| wanted.contains(id)),
            Wanted::AllOf(wanted) => wanted.iter().all(|id| ids_of(answer).contains(id)),
            Wanted::NoneOf(wanted) => !ids_of(answer).iter().any(|id| wanted.contains(id)),
            Wanted::Days {
                of_the_end,
                or_of_the_start,
                from,
                to,
            } => {
                let start = date.map(|date| date.start);
                let moment = if *of_the_end {
                    let instead = start.filter(|_| *or_of_the_start);
                    date.and_then(end_of).or(instead)
                } else {
                    start
                };
                moment.is_some_and(|moment| {
                    let day = clock.start_of_day(moment);
                    from.is_none_or(|from| day >= from) && to.is_none_or(|to| day <= to)
                })
            }
        }
    }
}

pub fn describe(
    fields: &[DatabaseField],
    condition: &Condition,
    clock: &Clock,
    name_of: &dyn Fn(&str) -> Option<String>,
) -> String {
    let field = fields.iter().find(|field| field.id == condition.field_id);
    let name = field.map_or("?", |field| field.name.as_str());
    let (number, of_the_end) = if condition.family == Family::Date {
        start_and_side(condition.number)
    } else {
        (condition.number, false)
    };
    let Some(op) = condition.family.op(number) else {
        return term_safe_line(&format!("{name} (condition {})", condition.number));
    };
    let mut text = name.to_string();
    if of_the_end {
        text.push_str(" end");
    }
    text.push(' ');
    text.push_str(phrase_of(condition.family, op));
    if op.takes_a_value() {
        text.push(' ');
        text.push_str(&match condition.wanted(clock) {
            Some(_) => shown_content(field, condition, clock, name_of),
            None if condition.family == Family::Select => "(no option: has no effect)".into(),
            None => "(no value: has no effect)".into(),
        });
    }
    term_safe_line(&text)
}

fn shown_content(
    field: Option<&DatabaseField>,
    condition: &Condition,
    clock: &Clock,
    name_of: &dyn Fn(&str) -> Option<String>,
) -> String {
    let content = condition.content.as_str();
    let day = |value: &Value| {
        moment(value).map_or_else(|| "?".to_string(), |at| clock.write(at, "YYYY-MM-DD"))
    };
    match condition.family {
        Family::Date => {
            let data: Value = serde_json::from_str(content).unwrap_or(Value::Null);
            if let Some(stamp) = data.get("timestamp") {
                return day(stamp);
            }
            if let (Some(from), Some(to)) = (data.get("start"), data.get("end")) {
                return format!("{} and {}", day(from), day(to));
            }
            let direction = text_in(&data, "relative_direction");
            if direction.is_empty() {
                return text_in(&data, "relative_date").to_string();
            }
            let amount = number_in(&data, "relative_amount").unwrap_or(1);
            let unit = text_in(&data, "relative_unit");
            if direction == "this" || amount == 1 {
                format!("{direction} {unit}")
            } else {
                format!("{direction} {amount} {unit}s")
            }
        }
        Family::Select => {
            let options = field.map(|field| select_options(&field.option));
            let options = options.unwrap_or_default();
            let names: Vec<String> = content
                .split(',')
                .map(|id| {
                    let option = options.iter().find(|option| option.id == id);
                    option.map_or_else(|| id.to_string(), |option| option.name.clone())
                })
                .collect();
            names.join(", ")
        }
        Family::Person | Family::Relation => match ids_in(content) {
            Some(ids) => {
                let names: Vec<String> = ids
                    .iter()
                    .map(|id| name_of(id).unwrap_or_else(|| id.clone()))
                    .collect();
                names.join(", ")
            }
            None => content.to_string(),
        },
        Family::Text => format!("{content:?}"),
        _ => content.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(id: &str, name: &str, field_type: i64, option: Value) -> DatabaseField {
        DatabaseField {
            id: id.into(),
            name: name.into(),
            field_type,
            primary: id == "title",
            option,
            options_by_type: json!({}),
        }
    }

    fn fields() -> Vec<DatabaseField> {
        let options = json!({"disable_color": false, "options": [
            {"id": "o1", "name": "To do", "color": "Purple"},
            {"id": "o2", "name": "Done", "color": "Pink"},
        ]});
        vec![
            field("title", "Title", FIELD_TYPE_RICH_TEXT, json!({})),
            field("price", "Price", FIELD_TYPE_NUMBER, json!({"format": 0})),
            field("pricet", "Price tag", FIELD_TYPE_RICH_TEXT, json!({})),
            field("done", "Done", FIELD_TYPE_CHECKBOX, json!({})),
            field("due", "Due", FIELD_TYPE_DATE_TIME, json!({})),
            field(
                "state",
                "State",
                FIELD_TYPE_SINGLE_SELECT,
                json!({"content": options.to_string()}),
            ),
            field(
                "twice",
                "Twice",
                FIELD_TYPE_FORMULA,
                json!({"expression": "prop(\"Price\") * 2"}),
            ),
            field("by", "Made by", FIELD_TYPE_CREATED_BY, json!({})),
            field(
                "tags",
                "Tags",
                FIELD_TYPE_MULTI_SELECT,
                json!({"content": options.to_string()}),
            ),
        ]
    }

    fn clock() -> Clock {
        Clock::at(Moment::from_seconds(1_797_336_000), "UTC").expect("a clock")
    }

    fn number(text: &str) -> (String, i64, String) {
        let fields = fields();
        let given = read(&fields, text).unwrap_or_else(|e| panic!("{text}: {e}"));
        (
            given.field.id.clone(),
            number_of(given.family, given.op, given.of_the_end),
            given.value,
        )
    }

    #[test]
    fn a_filter_is_read_as_a_field_a_condition_and_a_value() {
        for (text, id, condition, value) in [
            ("Price > 5", "price", 2, "5"),
            ("Price>=5", "price", 4, "5"),
            ("price is at most 5", "price", 5, "5"),
            ("Price tag contains new", "pricet", 2, "new"),
            ("\"Price tag\" is empty", "pricet", 6, ""),
            ("Title is \"empty\"", "title", 0, "empty"),
            ("Title is today", "title", 0, "today"),
            ("Title does not contain a = b", "title", 3, "a = b"),
            ("Done is checked", "done", 0, ""),
            ("Done = no", "done", 1, ""),
            ("Done is not checked", "done", 1, ""),
            ("Due before 2026-12-24", "due", 1, "2026-12-24"),
            ("Due <= today", "due", 3, "today"),
            ("Due is today", "due", 16, ""),
            ("Due end is today", "due", 22, ""),
            ("Due end after 2026-01-01", "due", 10, "2026-01-01"),
            ("Due is in the past 7 days", "due", 28, "past 7 days"),
            ("State is not To do", "state", 1, "To do"),
            ("State is any of To do, Done", "state", 0, "To do, Done"),
            ("State is Any Of To do", "state", 0, "To do"),
            ("State is not any of To do, Done", "state", 1, "To do, Done"),
            ("State is \"any of\"", "state", 0, "any of"),
            ("Tags is any of To do, Done", "tags", 2, "To do, Done"),
            ("Tags is not any of To do", "tags", 3, "To do"),
            ("Tags is To do", "tags", 0, "To do"),
            ("Title is any of these", "title", 0, "any of these"),
            ("Twice > 3", "twice", 2, "3"),
            ("Made by is ada", "by", 0, "ada"),
        ] {
            let wanted = (id.to_string(), condition, value.to_string());
            assert_eq!(number(text), wanted, "{text}");
        }
    }

    #[test]
    fn a_filter_that_cannot_be_read_says_what_would_fit() {
        let fields = fields();
        let refused = |text: &str| match read(&fields, text) {
            Ok(_) => panic!("{text} was read"),
            Err(e) => e.to_string(),
        };
        assert!(refused("Colour is red").contains("(fields: \"Title\", \"Price\""));
        assert!(refused("Price contains 5").contains("=, !=, >, <, >=, <="));
        assert!(refused("Title is").contains("'Title is empty'"));
        assert!(refused("Title").contains("starts with"));
        assert!(refused("State is any of").contains("has no value"));
    }

    fn fits(family: Family, number: i64, content: &str, answer: &Answer) -> bool {
        let condition = Condition {
            field_id: "f".into(),
            family,
            number,
            content: content.into(),
            hangs_on_today: false,
        };
        condition
            .test(&clock())
            .is_none_or(|test| test.fits(&clock(), &|_| answer.clone()))
    }

    #[test]
    fn a_filter_without_content_lets_every_row_pass() {
        for (family, number) in [
            (Family::Text, 2),
            (Family::Number, 0),
            (Family::Select, 0),
            (Family::Person, 0),
            (Family::Relation, 2),
            (Family::Date, 0),
        ] {
            assert!(fits(family, number, "", &Answer::nothing()), "{family:?}");
        }
    }

    #[test]
    fn lists_of_ids_are_compared_as_the_web_app_does() {
        let chosen = |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|id| (*id).to_string()).collect();
            Answer::new(ids.join(", "), Meaning::Options(ids))
        };
        assert!(fits(Family::Select, 0, "a,b", &chosen(&["a"])));
        assert!(!fits(Family::Select, 0, "a", &chosen(&["a", "b"])));
        assert!(!fits(Family::Select, 0, "a", &chosen(&[])));
        assert!(fits(Family::Select, 1, "a", &chosen(&[])));
        assert!(fits(Family::Select, 2, "a,c", &chosen(&["b", "c"])));
        assert!(fits(Family::Select, 3, "a", &chosen(&["b"])));
        let people = |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|id| (*id).to_string()).collect();
            Answer::new("", Meaning::People(ids))
        };
        assert!(!fits(Family::Person, 0, "[\"a\",\"b\"]", &people(&["a"])));
        assert!(fits(Family::Person, 0, "[\"a\"]", &people(&["a", "b"])));
        assert!(fits(Family::Person, 2, "", &people(&[])));
    }

    #[test]
    fn a_filter_date_with_any_form_of_a_zone_is_refused_in_the_same_words() {
        let clock = Clock::here();
        for text in [
            "2025-04-06Z",
            "2025-04-06z",
            "2025-04-06+08:00",
            "2025-04-06-03:30",
            "2025-04-06+0800",
            "2025-04-06+08",
            "2025-04-06 +08:00",
            "2025-04-06 UTC",
            "2025-04-06T10:00:00Z",
            "2025-04-06T10:00+01:00",
            "April 6, 2025Z",
            "04/06/2025-03:30",
        ] {
            let error = day_in(&clock, text).unwrap_err().to_string();
            assert!(error.contains("names a time zone"), "{text}: {error}");
        }
        for text in [
            "2025-04-06",
            "2025/4/6",
            "20250406",
            "2025-04-06 10:00",
            "2025-04-06T10:00:00.000",
            "6 April 2025",
            "04/06/2025",
            "2025-04-06 5 pm",
            "today",
        ] {
            assert!(day_in(&clock, text).is_ok(), "{text}");
        }
    }

    #[test]
    fn a_filter_date_that_does_not_exist_is_refused() {
        let clock = Clock::here();
        for text in [
            "2025-02-30",
            "2025-13-01",
            "2025-04-31",
            "2025/02/29",
            "02/30/2025",
        ] {
            let error = day_in(&clock, text).unwrap_err().to_string();
            assert!(error.contains("is not a date"), "{text}: {error}");
        }
        assert!(day_in(&clock, "2024-02-29").is_ok());
    }

    #[test]
    fn dates_are_compared_by_day_and_a_week_starts_on_monday() {
        let at = |text: &str| {
            let date = clock().read(text).expect("a date");
            Answer::new(text, Meaning::Date(date))
        };
        let today = "2026-12-15 08:00";
        let on = json!({"timestamp": 1_797_379_199}).to_string();
        assert!(fits(Family::Date, 0, &on, &at(today)));
        assert!(!fits(Family::Date, 1, &on, &at(today)));
        assert!(fits(Family::Date, 3, &on, &at(today)));
        assert!(fits(Family::Date, 16, "", &at(today)));
        assert!(fits(Family::Date, 19, "", &at("2026-12-14")));
        assert!(fits(Family::Date, 19, "", &at("2026-12-20")));
        assert!(!fits(Family::Date, 19, "", &at("2026-12-21")));
        assert!(fits(Family::Date, 21, "", &at("2026-12-21")));
        assert!(fits(Family::Date, 14, "", &at(today)));
        assert!(fits(Family::Date, 22, "", &at(today)));
        assert!(!fits(Family::Date, 8, &on, &at(today)));
        for (span, day, inside) in [
            ("past 7 days", "2026-12-08", true),
            ("past 7 days", "2026-12-07", false),
            ("this month", "2026-12-31", true),
            ("this year", "2026-01-01", true),
            ("next 2 weeks", "2026-12-30", false),
        ] {
            let content = span_in(span).expect(span).to_string();
            assert_eq!(fits(Family::Date, 28, &content, &at(day)), inside, "{span}");
        }
    }

    #[test]
    fn a_filter_is_told_in_the_words_it_can_be_given_in() {
        let fields = fields();
        for (id, number, content, told) in [
            ("price", 2, "5", "Price > 5"),
            ("title", 2, "new", "Title contains \"new\""),
            ("done", 0, "", "Done is checked"),
            ("state", 0, "o1,o2", "State is To do, Done"),
            (
                "due",
                8,
                "{\"timestamp\":1797336000}",
                "Due end on 2026-12-15",
            ),
            ("due", 16, "", "Due is today"),
            ("state", 0, "", "State is (no option: has no effect)"),
            (
                "state",
                3,
                " ",
                "State does not contain (no option: has no effect)",
            ),
            ("state", 4, "", "State is empty"),
            ("title", 2, "", "Title contains (no value: has no effect)"),
            ("price", 2, "", "Price > (no value: has no effect)"),
            ("due", 0, "", "Due on (no value: has no effect)"),
        ] {
            let filter = json!({"field_id": id, "condition": number, "content": content});
            let condition = stored_condition(&fields, &filter)
                .expect("readable")
                .expect("a known field");
            assert_eq!(describe(&fields, &condition, &clock(), &|_| None), told);
        }
    }
}
