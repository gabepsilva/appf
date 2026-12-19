use std::collections::HashSet;

use appf_core::collab_edit::*;
use appf_core::collab_fields::{DatabaseField, COUNT_OF_A_ROLLUP};
use appf_formula::{round_to, DateValue, Moment, NumberFormat};
use serde_json::Value;

use crate::book::{Answer, Meaning};
use crate::held::number_format;
use crate::values::{number_in, text_in};

const ORIGINAL_LIST: i64 = 1;
const UNIQUE_LIST: i64 = 2;

pub struct Calculation {
    pub id: i64,
    pub show_as: i64,
    pub counted_options: Vec<String>,
}

pub fn counts_options(calculation: i64) -> bool {
    matches!(calculation, 18 | 21)
}

impl Calculation {
    pub fn of(option: &Value) -> Calculation {
        let condition = text_in(option, "condition_value");
        let counted_options = match serde_json::from_str::<Vec<String>>(condition) {
            Ok(ids) => ids,
            Err(_) if condition.is_empty() => Vec::new(),
            Err(_) => vec![condition.to_string()],
        };
        Calculation {
            id: number_in(option, "calculation_type").unwrap_or(COUNT_OF_A_ROLLUP),
            show_as: number_in(option, "show_as").unwrap_or(0),
            counted_options,
        }
    }

    fn is_a_list(&self) -> bool {
        matches!(self.show_as, ORIGINAL_LIST | UNIQUE_LIST)
    }
}

fn numbers(answers: &[Answer]) -> Vec<f64> {
    answers
        .iter()
        .filter_map(|answer| match answer.meaning {
            Meaning::Number(number) => Some(number),
            _ => None,
        })
        .collect()
}

fn middle(numbers: &[f64]) -> Option<f64> {
    let mut sorted = numbers.to_vec();
    sorted.sort_by(f64::total_cmp);
    let half = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted.get(half).copied()
    } else {
        Some((sorted.get(half.checked_sub(1)?)? + sorted.get(half)?) / 2.0)
    }
}

fn most_frequent(numbers: &[f64]) -> Option<f64> {
    let mut counted: Vec<(f64, usize)> = Vec::new();
    for number in numbers {
        let rounded = (number * 100.0).round() / 100.0;
        match counted.iter_mut().find(|(known, _)| *known == rounded) {
            Some((_, count)) => *count += 1,
            None => counted.push((rounded, 1)),
        }
    }
    let most = counted.iter().map(|(_, count)| *count).max()?;
    counted
        .into_iter()
        .find(|(_, count)| *count == most)
        .map(|(number, _)| number)
}

fn count(amount: usize) -> Answer {
    Answer::new(amount.to_string(), Meaning::Number(amount as f64))
}

fn percent(amount: usize, linked: usize) -> Answer {
    if linked == 0 {
        return Answer::nothing();
    }
    let share = amount as f64 / linked as f64 * 100.0;
    Answer::new(format!("{share:.1}%"), Meaning::Number(share))
}

fn length_of_days(from: Moment, to: Moment) -> String {
    let several = |amount: i64, unit: &str| {
        let ending = if amount == 1 { "" } else { "s" };
        format!("{amount} {unit}{ending}")
    };
    let seconds = to.seconds() - from.seconds();
    let days = seconds / 86_400;
    match (days / 365, days % 365) {
        (0, 0) if seconds >= 3600 => several(seconds / 3600, "hour"),
        (0, 0) => several(seconds / 60, "minute"),
        (0, days) => several(days, "day"),
        (years, 0) => several(years, "year"),
        (years, days) => format!("{}, {}", several(years, "year"), several(days, "day")),
    }
}

pub fn roll_up(
    calculation: &Calculation,
    target: Option<&DatabaseField>,
    linked: usize,
    answers: &[Answer],
    text_of_date: &dyn Fn(&DateValue) -> String,
) -> Answer {
    let is_blank = |answer: &&Answer| answer.text.trim().is_empty();
    if calculation.is_a_list() {
        let mut seen = HashSet::new();
        let items: Vec<Answer> = answers
            .iter()
            .filter(|answer| !is_blank(answer))
            .filter(|answer| {
                calculation.show_as == ORIGINAL_LIST || seen.insert(answer.text.clone())
            })
            .cloned()
            .collect();
        let texts: Vec<&str> = items.iter().map(|item| item.text.as_str()).collect();
        return Answer::new(texts.join(", "), Meaning::List(items));
    }
    if calculation.id == COUNT_OF_A_ROLLUP {
        return count(linked);
    }
    let Some(target) = target else {
        return Answer::nothing();
    };
    let numbers = numbers(answers);
    let format = match target.field_type {
        FIELD_TYPE_NUMBER | FIELD_TYPE_FORMULA => number_format(&target.option),
        _ => NumberFormat::PLAIN,
    };
    let number = |value: Option<f64>| {
        value.map_or_else(Answer::nothing, |value| {
            let shown = round_to(value, 2.0) + 0.0;
            Answer::new(format.write(shown), Meaning::Number(value))
        })
    };
    let dates: Vec<DateValue> = answers
        .iter()
        .filter_map(|answer| match answer.meaning {
            Meaning::Date(date) => Some(date),
            _ => None,
        })
        .collect();
    let date = |value: Option<&DateValue>| {
        value.map_or_else(Answer::nothing, |value| {
            let alone = DateValue::single(value.start, value.with_time);
            Answer::new(text_of_date(&alone), Meaning::Date(alone))
        })
    };
    let ticked = |wanted: bool| {
        answers
            .iter()
            .filter(|answer| match answer.meaning {
                Meaning::Check(flag) => flag == wanted,
                _ => !wanted,
            })
            .count()
    };
    let can_be_ticked = target.field_type == FIELD_TYPE_CHECKBOX
        || answers
            .iter()
            .any(|answer| matches!(answer.meaning, Meaning::Check(_)));
    let blank = answers.iter().filter(is_blank).count();
    let least = numbers.iter().copied().reduce(f64::min);
    let most = numbers.iter().copied().reduce(f64::max);
    let sum: f64 = numbers.iter().sum();
    let any_numbers = !numbers.is_empty();
    let first = dates.iter().min_by_key(|date| date.start);
    let last = dates.iter().max_by_key(|date| date.start);
    match calculation.id {
        0 => number(any_numbers.then(|| sum / numbers.len() as f64)),
        1 => number(most),
        2 => number(middle(&numbers)),
        3 => number(least),
        4 => number(any_numbers.then_some(sum)),
        6 => count(blank),
        7 => count(answers.len() - blank),
        8 => date(first),
        9 => date(last),
        10 => match (first, last) {
            (Some(first), Some(last)) if dates.len() > 1 => Answer::new(
                length_of_days(first.start, last.start),
                Meaning::Date(DateValue {
                    start: first.start,
                    end: Some(last.start),
                    with_time: first.with_time || last.with_time,
                }),
            ),
            _ => Answer::nothing(),
        },
        11 => number(
            most.zip(least)
                .filter(|_| numbers.len() > 1)
                .map(|(a, b)| a - b),
        ),
        12 => number(most_frequent(&numbers)),
        13 | 14 | 19 | 20 if !can_be_ticked => match calculation.id {
            13 | 14 if linked == 0 => count(0),
            _ => Answer::nothing(),
        },
        13 => count(ticked(true)),
        14 => count(ticked(false)),
        15 => percent(blank, linked),
        16 => percent(answers.len() - blank, linked),
        17 => count(unique(answers)),
        18 | 21 => {
            let chosen = answers
                .iter()
                .filter(|answer| match &answer.meaning {
                    Meaning::Options(ids) => ids
                        .iter()
                        .any(|id| calculation.counted_options.contains(id)),
                    _ => false,
                })
                .count();
            match calculation.id {
                _ if calculation.counted_options.is_empty() => Answer::nothing(),
                18 => count(chosen),
                _ => percent(chosen, linked),
            }
        }
        19 => percent(ticked(true), linked),
        20 => percent(ticked(false), linked),
        _ => Answer::nothing(),
    }
}

fn unique(answers: &[Answer]) -> usize {
    answers
        .iter()
        .filter(|answer| !answer.text.trim().is_empty())
        .map(|answer| match &answer.meaning {
            Meaning::Options(ids) => {
                let mut ids = ids.clone();
                ids.sort();
                ids.join(",")
            }
            _ => answer.text.clone(),
        })
        .collect::<HashSet<String>>()
        .len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(field_type: i64, option: Value) -> DatabaseField {
        DatabaseField {
            id: "t".into(),
            name: "Target".into(),
            field_type,
            primary: false,
            option,
            options_by_type: json!({}),
        }
    }

    fn rolled(id: i64, show_as: i64, target: &DatabaseField, answers: &[Answer]) -> String {
        let option = json!({"calculation_type": id, "show_as": show_as, "condition_value": "a"});
        roll_up(
            &Calculation::of(&option),
            Some(target),
            answers.len(),
            answers,
            &|date| format!("day {}", date.start.seconds() / 86_400),
        )
        .text
    }

    #[test]
    fn numbers_are_rolled_up_in_the_format_of_their_field() {
        let price = target(FIELD_TYPE_NUMBER, json!({"format": 1}));
        let mut answers: Vec<Answer> = [2.0, 5.5, 5.5, 1.0]
            .map(|n| Answer::new(n.to_string(), Meaning::Number(n)))
            .to_vec();
        answers.push(Answer::nothing());
        for (id, shown) in [
            (0, "$3.5"),
            (1, "$5.5"),
            (2, "$3.75"),
            (3, "$1"),
            (4, "$14"),
            (5, "5"),
            (6, "1"),
            (7, "4"),
            (11, "$4.5"),
            (12, "$5.5"),
            (15, "20.0%"),
            (16, "80.0%"),
            (17, "3"),
        ] {
            assert_eq!(rolled(id, 0, &price, &answers), shown, "calculation {id}");
        }
        assert_eq!(rolled(4, 0, &price, &[]), "");
        assert_eq!(rolled(4, 1, &price, &answers), "2, 5.5, 5.5, 1");
        assert_eq!(rolled(4, 2, &price, &answers), "2, 5.5, 1");
    }

    #[test]
    fn dates_ticks_and_options_are_rolled_up() {
        let day = |n: i64| {
            let date = DateValue::single(Moment::from_seconds(n * 86_400), false);
            Answer::new(format!("day {n}"), Meaning::Date(date))
        };
        let dates = [day(400), day(3), day(40)];
        let due = target(FIELD_TYPE_DATE_TIME, json!({}));
        assert_eq!(rolled(8, 0, &due, &dates), "day 3");
        assert_eq!(rolled(9, 0, &due, &dates), "day 400");
        assert_eq!(rolled(10, 0, &due, &dates), "1 year, 32 days");
        assert_eq!(rolled(10, 0, &due, &dates[..1]), "");

        let tick = |flag| Answer::new(if flag { "Yes" } else { "No" }, Meaning::Check(flag));
        let ticks = [tick(true), tick(false), Answer::nothing(), tick(true)];
        let done = target(FIELD_TYPE_CHECKBOX, json!({}));
        assert_eq!(rolled(13, 0, &done, &ticks), "2");
        assert_eq!(rolled(14, 0, &done, &ticks), "2");
        assert_eq!(rolled(19, 0, &done, &ticks), "50.0%");

        let chosen = |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|id| (*id).to_string()).collect();
            Answer::new(ids.join(", "), Meaning::Options(ids))
        };
        let tags = [chosen(&["a", "b"]), chosen(&["b", "a"]), chosen(&["b"])];
        let tag = target(FIELD_TYPE_MULTI_SELECT, json!({}));
        assert_eq!(rolled(18, 0, &tag, &tags), "2");
        assert_eq!(rolled(21, 0, &tag, &tags), "66.7%");
        assert_eq!(rolled(17, 0, &tag, &tags), "2");
    }
}
