use std::cmp::Ordering;

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, Zoned};

use crate::value::DateValue;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(pub i64);

impl Moment {
    pub fn from_seconds(seconds: i64) -> Moment {
        Moment(seconds.saturating_mul(1000))
    }

    pub fn seconds(self) -> i64 {
        self.0.div_euclid(1000)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Year,
    Quarter,
    Month,
    Week,
    Day,
    Hour,
    Minute,
    Second,
}

impl Unit {
    pub fn named(name: &str) -> Option<Unit> {
        let name = name.trim().to_lowercase();
        Some(match name.strip_suffix('s').unwrap_or(&name) {
            "year" => Unit::Year,
            "quarter" => Unit::Quarter,
            "month" => Unit::Month,
            "week" => Unit::Week,
            "day" => Unit::Day,
            "hour" => Unit::Hour,
            "minute" => Unit::Minute,
            "second" => Unit::Second,
            _ => return None,
        })
    }

    pub fn is_part_of_a_day(self) -> bool {
        matches!(self, Unit::Hour | Unit::Minute | Unit::Second)
    }

    fn months(self) -> Option<i64> {
        match self {
            Unit::Year => Some(12),
            Unit::Quarter => Some(3),
            Unit::Month => Some(1),
            _ => None,
        }
    }

    fn milliseconds(self) -> i64 {
        match self {
            Unit::Second => 1000,
            Unit::Minute => 60_000,
            Unit::Hour => 3_600_000,
            Unit::Week => 7 * DAY,
            _ => DAY,
        }
    }
}

const DAY: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DateStyle {
    #[default]
    Local,
    Us,
    Iso,
    Friendly,
    DayMonthYear,
}

impl DateStyle {
    pub const NAMED: [(&'static str, DateStyle); 5] = [
        ("local", DateStyle::Local),
        ("us", DateStyle::Us),
        ("iso", DateStyle::Iso),
        ("friendly", DateStyle::Friendly),
        ("dmy", DateStyle::DayMonthYear),
    ];

    pub fn id(self) -> i64 {
        match self {
            DateStyle::Local => 0,
            DateStyle::Us => 1,
            DateStyle::Iso => 2,
            DateStyle::Friendly => 3,
            DateStyle::DayMonthYear => 4,
        }
    }

    pub fn from_id(id: i64) -> Option<DateStyle> {
        Self::NAMED
            .iter()
            .map(|(_, style)| *style)
            .find(|style| style.id() == id)
    }

    fn pattern(self) -> &'static str {
        match self {
            DateStyle::Local => "MM/DD/YYYY",
            DateStyle::Us => "YYYY/MM/DD",
            DateStyle::Iso => "YYYY-MM-DD",
            DateStyle::Friendly => "MMM DD, YYYY",
            DateStyle::DayMonthYear => "DD/MM/YYYY",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimeStyle {
    #[default]
    TwelveHours,
    TwentyFourHours,
}

impl TimeStyle {
    pub const NAMED: [(&'static str, TimeStyle); 2] = [
        ("12", TimeStyle::TwelveHours),
        ("24", TimeStyle::TwentyFourHours),
    ];

    pub fn id(self) -> i64 {
        match self {
            TimeStyle::TwelveHours => 0,
            TimeStyle::TwentyFourHours => 1,
        }
    }

    pub fn from_id(id: i64) -> Option<TimeStyle> {
        Self::NAMED
            .iter()
            .map(|(_, style)| *style)
            .find(|style| style.id() == id)
    }

    fn pattern(self) -> &'static str {
        match self {
            TimeStyle::TwelveHours => "h:mm A",
            TimeStyle::TwentyFourHours => "HH:mm",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Clock {
    pub now: Moment,
    zone: TimeZone,
}

impl Clock {
    pub fn here() -> Clock {
        Clock {
            now: Moment(Timestamp::now().as_millisecond()),
            zone: TimeZone::system(),
        }
    }

    pub fn at(now: Moment, zone: &str) -> Option<Clock> {
        let zone = TimeZone::get(zone).ok()?;
        Some(Clock { now, zone })
    }

    fn local(&self, moment: Moment) -> Option<Zoned> {
        let stamp = Timestamp::from_millisecond(moment.0).ok()?;
        Some(stamp.to_zoned(self.zone.clone()))
    }

    fn moment_of(&self, at: DateTime) -> Option<Moment> {
        let zoned = at.to_zoned(self.zone.clone()).ok()?;
        Some(Moment(zoned.timestamp().as_millisecond()))
    }

    pub fn start_of_day(&self, moment: Moment) -> Moment {
        self.local(moment)
            .and_then(|at| at.start_of_day().ok())
            .map_or(moment, |at| Moment(at.timestamp().as_millisecond()))
    }

    pub fn today(&self) -> Moment {
        self.start_of_day(self.now)
    }

    pub fn day(&self, moment: Moment) -> Option<Date> {
        self.local(moment).map(|at| at.date())
    }

    pub fn noon_of(&self, day: Date) -> Option<Moment> {
        self.moment_of(day.at(12, 0, 0, 0))
    }

    pub fn start_of(&self, day: Date) -> Option<Moment> {
        self.moment_of(day.at(0, 0, 0, 0))
    }

    pub fn compare(&self, a: Moment, b: Moment, with_time: bool) -> Ordering {
        if with_time {
            a.cmp(&b)
        } else {
            self.start_of_day(a).cmp(&self.start_of_day(b))
        }
    }

    pub fn parts(&self, moment: Moment) -> Option<Parts> {
        self.local(moment).map(|at| Parts { at })
    }

    pub fn shift(&self, moment: Moment, amount: f64, unit: Unit) -> Option<Moment> {
        if unit.is_part_of_a_day() {
            let change = amount * unit.milliseconds() as f64;
            return Some(Moment((moment.0 as f64 + change) as i64));
        }
        let at = self.local(moment)?;
        let span = match unit.months() {
            Some(1) => {
                let month = f64::from(at.month());
                Span::new()
                    .try_months((month - 1.0 + amount).trunc() as i64 - i64::from(at.month() - 1))
                    .ok()?
            }
            Some(months) if unit == Unit::Quarter => {
                return self.shift(moment, amount * months as f64, Unit::Month)
            }
            Some(_) => {
                let year = f64::from(at.year());
                Span::new()
                    .try_years((year + amount).trunc() as i64 - i64::from(at.year()))
                    .ok()?
            }
            None => {
                let days = amount * (unit.milliseconds() / DAY) as f64;
                Span::new().try_days((days + 0.5).floor() as i64).ok()?
            }
        };
        self.moment_of(at.datetime().checked_add(span).ok()?)
    }

    pub fn between(&self, later: Moment, earlier: Moment, unit: Unit) -> Option<f64> {
        let distance = if let Some(months) = unit.months() {
            self.months_between(later, earlier)? / months as f64
        } else if unit.is_part_of_a_day() {
            (later.0 - earlier.0) as f64 / unit.milliseconds() as f64
        } else {
            let wall = |moment: Moment| {
                let offset = self.local(moment)?.offset().seconds();
                Some(moment.0 + i64::from(offset) * 1000)
            };
            (wall(later)? - wall(earlier)?) as f64 / unit.milliseconds() as f64
        };
        Some(distance.trunc() + 0.0)
    }

    fn months_between(&self, later: Moment, earlier: Moment) -> Option<f64> {
        let (a, b) = (self.local(later)?, self.local(earlier)?);
        if a.day() < b.day() {
            return self.months_between(earlier, later).map(|months| -months);
        }
        let whole = (i64::from(b.year()) - i64::from(a.year())) * 12 + i64::from(b.month())
            - i64::from(a.month());
        let anchor = self.shift(later, whole as f64, Unit::Month)?;
        let before = earlier < anchor;
        let next = whole + if before { -1 } else { 1 };
        let other = self.shift(later, next as f64, Unit::Month)?;
        let length = (other.0 - anchor.0).abs() as f64;
        Some(-(whole as f64 + (earlier.0 - anchor.0) as f64 / length))
    }

    pub fn write(&self, moment: Moment, pattern: &str) -> String {
        self.local(moment)
            .map(|at| write_with(&at, pattern))
            .unwrap_or_default()
    }

    pub fn span(&self, date: &DateValue, pattern: &str) -> String {
        let start = self.write(date.start, pattern);
        match date.end {
            Some(end) => format!("{start} → {}", self.write(end, pattern)),
            None => start,
        }
    }

    pub fn styled(&self, date: &DateValue, day: DateStyle, time: TimeStyle) -> String {
        if date.with_time {
            self.span(date, &format!("{} {}", day.pattern(), time.pattern()))
        } else {
            self.span(date, day.pattern())
        }
    }

    pub fn read(&self, text: &str) -> Option<DateValue> {
        let text = text.trim();
        if let Ok(stamp) = text.parse::<Timestamp>() {
            return Some(DateValue::single(Moment(stamp.as_millisecond()), true));
        }
        let (day, rest) = read_day(text)?;
        let rest = rest.trim_start_matches(['T', 't', ' ', ',']).trim();
        let time = if rest.is_empty() {
            None
        } else {
            Some(read_time(rest)?)
        };
        let at = day.to_datetime(time.unwrap_or(Time::midnight()));
        Some(DateValue::single(self.moment_of(at)?, time.is_some()))
    }
}

fn leading_number(text: &str, most: usize) -> Option<(i16, &str)> {
    let length = text
        .bytes()
        .take(most)
        .take_while(u8::is_ascii_digit)
        .count();
    let value = text.get(..length)?.parse().ok()?;
    Some((value, &text[length..]))
}

fn month_named(word: &str) -> Option<i8> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let word = word.to_lowercase();
    let found =
        (word.len() >= 3).then(|| MONTHS.iter().position(|name| name.starts_with(&word)))?;
    i8::try_from(found? + 1).ok()
}

fn leading_word(text: &str) -> (&str, &str) {
    let length = text
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    text.split_at(length)
}

fn day_counted_on(year: i16, month: i16, day: i16) -> Option<Date> {
    Date::new(year, 1, 1)
        .ok()?
        .checked_add(Span::new().months(i64::from(month) - 1))
        .ok()?
        .checked_add(Span::new().days(i64::from(day) - 1))
        .ok()
}

fn year_first(text: &str) -> Option<([i16; 3], &str)> {
    let (year, mut rest) = leading_number(text, 4)?;
    if text.len() - rest.len() != 4 {
        return None;
    }
    let mut parts = [year, 1, 1];
    for part in &mut parts[1..] {
        let after = rest.strip_prefix(['-', '/']).unwrap_or(rest);
        let Some((value, left)) = leading_number(after, 2) else {
            break;
        };
        (*part, rest) = (value, left);
    }
    Some((parts, rest))
}

pub fn names_a_day_that_does_not_exist(text: &str) -> bool {
    year_first(text.trim()).is_some_and(|([year, month, day], _)| {
        let part = |n: i16| i8::try_from(n).unwrap_or(0);
        Date::new(year, part(month), part(day)).is_err()
    })
}

pub fn names_a_time_zone(text: &str) -> bool {
    let Some((_, rest)) = read_day(text.trim()) else {
        return false;
    };
    let rest = rest.trim().to_ascii_lowercase();
    let has_an_offset = rest
        .match_indices(['+', '-'])
        .any(|(at, _)| rest[at + 1..].starts_with(|c: char| c.is_ascii_digit()));
    has_an_offset || ["z", "utc", "gmt"].iter().any(|zone| rest.ends_with(zone))
}

fn read_day(text: &str) -> Option<(Date, &str)> {
    let small = |n: i16| i8::try_from(n).ok();
    let (word, rest) = leading_word(text);
    if !word.is_empty() {
        let month = month_named(word)?;
        let (day, rest) = leading_number(rest.trim_start_matches(['.', ' ']), 2)?;
        let (year, rest) = leading_number(rest.trim_start_matches([',', ' ']), 4)?;
        return Some((Date::new(year, month, small(day)?).ok()?, rest));
    }
    if let Some(([year, month, day], rest)) = year_first(text) {
        return Some((day_counted_on(year, month, day)?, rest));
    }
    let (first, rest) = leading_number(text, 4)?;
    if let Some(rest) = rest.strip_prefix('/') {
        let (day, rest) = leading_number(rest, 2)?;
        let (year, rest) = leading_number(rest.strip_prefix('/')?, 4)?;
        return Some((Date::new(year, small(first)?, small(day)?).ok()?, rest));
    }
    let (word, rest) = leading_word(rest.trim_start_matches(' '));
    let month = month_named(word)?;
    let (year, rest) = leading_number(rest.trim_start_matches([',', ' ', '.']), 4)?;
    Some((Date::new(year, month, small(first)?).ok()?, rest))
}

fn read_time(text: &str) -> Option<Time> {
    let lower = text.to_lowercase();
    let (clock, afternoon) = match (lower.strip_suffix("pm"), lower.strip_suffix("am")) {
        (Some(clock), _) => (clock.trim(), Some(true)),
        (_, Some(clock)) => (clock.trim(), Some(false)),
        _ => (lower.as_str(), None),
    };
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut parts = clock.split(':');
    let mut next = |least: Option<i8>| match parts.next() {
        Some(part) => part.parse::<i8>().ok(),
        None => least,
    };
    let (hour, minute, second) = (next(None)?, next(Some(0))?, next(Some(0))?);
    let hour = match afternoon {
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some(after) => hour % 12 + if after { 12 } else { 0 },
        None => hour,
    };
    let millisecond = if fraction.is_empty() {
        0
    } else {
        format!("{fraction:0<3}").get(..3)?.parse::<i32>().ok()?
    };
    Time::new(hour, minute, second, millisecond * 1_000_000).ok()
}

pub struct Parts {
    at: Zoned,
}

impl Parts {
    pub fn minute(&self) -> f64 {
        f64::from(self.at.minute())
    }

    pub fn hour(&self) -> f64 {
        f64::from(self.at.hour())
    }

    pub fn weekday(&self) -> f64 {
        f64::from(self.at.weekday().to_monday_one_offset())
    }

    pub fn day(&self) -> f64 {
        f64::from(self.at.day())
    }

    pub fn week(&self) -> f64 {
        f64::from(self.at.date().iso_week_date().week())
    }

    pub fn month(&self) -> f64 {
        f64::from(self.at.month())
    }

    pub fn year(&self) -> f64 {
        f64::from(self.at.year())
    }
}

fn ordinal(number: i64) -> String {
    let ending = match (number % 100, number % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{number}{ending}")
}

fn week_from_sunday(day: Date) -> (i64, i64) {
    let first_sunday_week = |year: i16| {
        let first = Date::new(year, 1, 1).ok()?;
        let back = i64::from(first.weekday().to_sunday_zero_offset());
        first.checked_sub(Span::new().days(back)).ok()
    };
    let year = [day.year() + 1, day.year()]
        .into_iter()
        .find(|year| first_sunday_week(*year).is_some_and(|start| start <= day))
        .unwrap_or(day.year());
    let days = first_sunday_week(year)
        .and_then(|start| day.since(start).ok())
        .map_or(0, |span| i64::from(span.get_days()));
    (i64::from(year), days / 7 + 1)
}

const PIECES: [&str; 47] = [
    "YYYY", "YY", "Y", "MMMM", "MMM", "MM", "Mo", "M", "DDDD", "DDDo", "DDD", "DD", "Do", "D",
    "dddd", "ddd", "dd", "d", "gggg", "GGGG", "HH", "H", "hh", "h", "kk", "k", "mm", "m", "SSS",
    "ss", "s", "ww", "wo", "w", "WW", "Wo", "W", "ZZ", "Z", "Q", "A", "a", "E", "e", "X", "x",
    "zzz",
];

fn write_with(at: &Zoned, pattern: &str) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        if let Some((literal, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            out.push_str(literal);
            rest = after;
        } else if let Some(piece) = PIECES.iter().find(|piece| rest.starts_with(**piece)) {
            out.push_str(&write_piece(at, piece));
            rest = &rest[piece.len()..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

fn weekday_name(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn write_piece(at: &Zoned, piece: &str) -> String {
    let twelve = |hour: i8| if hour % 12 == 0 { 12 } else { hour % 12 };
    let month_name = MONTH_NAMES[usize::try_from(at.month() - 1).unwrap_or(0)];
    let iso = at.date().iso_week_date();
    let offset = |separator: &str| {
        let minutes = at.offset().seconds() / 60;
        let sign = if minutes < 0 { '-' } else { '+' };
        let minutes = minutes.abs();
        format!("{sign}{:02}{separator}{:02}", minutes / 60, minutes % 60)
    };
    match piece {
        "YYYY" => format!("{:04}", at.year()),
        "YY" => format!("{:02}", at.year().rem_euclid(100)),
        "Y" => at.year().to_string(),
        "MMMM" => month_name.to_string(),
        "MMM" => month_name[..3].to_string(),
        "MM" => format!("{:02}", at.month()),
        "Mo" => format!("{}o", at.month()),
        "M" => at.month().to_string(),
        "DDDD" => format!("{:03}", at.day_of_year()),
        "DDDo" => ordinal(i64::from(at.day_of_year())),
        "DDD" => at.day_of_year().to_string(),
        "DD" => format!("{:02}", at.day()),
        "Do" => ordinal(i64::from(at.day())),
        "D" => at.day().to_string(),
        "dddd" => weekday_name(at.weekday()).to_string(),
        "ddd" => weekday_name(at.weekday())[..3].to_string(),
        "dd" => weekday_name(at.weekday())[..2].to_string(),
        "d" | "e" => at.weekday().to_sunday_zero_offset().to_string(),
        "E" => at.weekday().to_monday_one_offset().to_string(),
        "gggg" => week_from_sunday(at.date()).0.to_string(),
        "GGGG" => iso.year().to_string(),
        "HH" => format!("{:02}", at.hour()),
        "H" => at.hour().to_string(),
        "hh" => format!("{:02}", twelve(at.hour())),
        "h" => twelve(at.hour()).to_string(),
        "kk" => format!("{:02}", if at.hour() == 0 { 24 } else { at.hour() }),
        "k" => if at.hour() == 0 { 24 } else { at.hour() }.to_string(),
        "mm" => format!("{:02}", at.minute()),
        "m" => at.minute().to_string(),
        "ss" => format!("{:02}", at.second()),
        "s" => at.second().to_string(),
        "SSS" => format!("{:03}", at.millisecond()),
        "ww" => format!("{:02}", week_from_sunday(at.date()).1),
        "wo" => ordinal(week_from_sunday(at.date()).1),
        "w" => week_from_sunday(at.date()).1.to_string(),
        "WW" => format!("{:02}", iso.week()),
        "Wo" => ordinal(i64::from(iso.week())),
        "W" => iso.week().to_string(),
        "ZZ" => offset(""),
        "Z" => offset(":"),
        "Q" => ((at.month() + 2) / 3).to_string(),
        "A" => if at.hour() < 12 { "AM" } else { "PM" }.to_string(),
        "a" => if at.hour() < 12 { "am" } else { "pm" }.to_string(),
        "X" => at.timestamp().as_second().to_string(),
        "x" => at.timestamp().as_millisecond().to_string(),
        "zzz" => at.time_zone().iana_name().unwrap_or("UTC").to_string(),
        other => other.to_string(),
    }
}
