#[derive(Debug, Clone, PartialEq)]
struct Digits {
    negative: bool,
    digits: Vec<u8>,
    point: i32,
}

#[derive(Clone, Copy, PartialEq)]
enum Half {
    AwayFromZero,
    Up,
}

impl Digits {
    fn of(value: f64) -> Digits {
        let written = format!("{:e}", value.abs());
        let (mantissa, exponent) = written.split_once('e').unwrap_or((&written, "0"));
        Digits {
            negative: value.is_sign_negative() && value != 0.0,
            digits: mantissa
                .bytes()
                .filter(u8::is_ascii_digit)
                .map(|b| b - b'0')
                .collect(),
            point: exponent.parse::<i32>().unwrap_or(0) + 1,
        }
    }

    fn read(text: &str) -> Option<Digits> {
        let (negative, unsigned) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        let digits: Vec<u8> = whole.bytes().chain(fraction.bytes()).collect();
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        Some(Digits {
            negative,
            digits: digits.into_iter().map(|b| b - b'0').collect(),
            point: i32::try_from(whole.len()).ok()?,
        })
    }

    fn times_ten_to(mut self, power: i32) -> Digits {
        self.point += power;
        self
    }

    fn round(mut self, places: usize, half: Half) -> Digits {
        let keep = self.point + i32::try_from(places).unwrap_or(i32::MAX / 2);
        let Ok(keep) = usize::try_from(keep) else {
            self.digits = vec![0];
            self.point = 1;
            return self;
        };
        if keep >= self.digits.len() {
            return self;
        }
        let rest = self.digits.split_off(keep);
        let above_half = rest[0] > 5 || (rest[0] == 5 && rest[1..].iter().any(|d| *d > 0));
        let exactly_half = rest[0] == 5 && !above_half;
        if above_half || (exactly_half && (half == Half::AwayFromZero || !self.negative)) {
            self.increase_last();
        }
        self
    }

    fn increase_last(&mut self) {
        for digit in self.digits.iter_mut().rev() {
            if *digit < 9 {
                *digit += 1;
                return;
            }
            *digit = 0;
        }
        self.digits.insert(0, 1);
        self.point += 1;
    }

    fn parts(&self) -> (String, String) {
        let digit = |at: i32| {
            usize::try_from(at)
                .ok()
                .and_then(|at| self.digits.get(at))
                .map_or('0', |d| char::from(b'0' + d))
        };
        let whole: String = (0..self.point).map(digit).collect();
        let whole = whole.trim_start_matches('0');
        let length = i32::try_from(self.digits.len()).unwrap_or(i32::MAX);
        let fraction: String = (self.point..length.max(self.point)).map(digit).collect();
        (
            if whole.is_empty() { "0" } else { whole }.to_string(),
            fraction.trim_end_matches('0').to_string(),
        )
    }

    fn is_zero(&self) -> bool {
        self.digits.iter().all(|d| *d == 0)
    }

    fn plain(&self) -> String {
        let (whole, fraction) = self.parts();
        let sign = if self.negative && !self.is_zero() {
            "-"
        } else {
            ""
        };
        if fraction.is_empty() {
            format!("{sign}{whole}")
        } else {
            format!("{sign}{whole}.{fraction}")
        }
    }
}

const PLAIN_PRECISION: usize = 15;

pub fn plain_number(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    let value = if value.fract() == 0.0 {
        value
    } else {
        format!("{value:.*e}", PLAIN_PRECISION - 1)
            .parse()
            .unwrap_or(value)
    };
    let size = value.abs();
    if size != 0.0 && !(1e-6..1e21).contains(&size) {
        let written = format!("{value:e}");
        return match written.split_once('e') {
            Some((mantissa, exponent)) if !exponent.starts_with('-') => {
                format!("{mantissa}e+{exponent}")
            }
            _ => written,
        };
    }
    Digits::of(value).plain()
}

pub fn round_to(value: f64, places: f64) -> f64 {
    if !value.is_finite() || value == 0.0 {
        return value;
    }
    let places = places.trunc().clamp(0.0, 15.0) as usize;
    Digits::of(value)
        .round(places, Half::Up)
        .plain()
        .parse()
        .unwrap_or(value)
}

fn grouped(whole: &str, separator: char, indian: bool) -> String {
    let mut out = String::with_capacity(whole.len() * 4 / 3 + 1);
    for (index, digit) in whole.chars().enumerate() {
        let left = whole.len() - index;
        let starts_group = if indian {
            left == 3 || (left > 3 && left % 2 == 1)
        } else {
            left.is_multiple_of(3)
        };
        if index > 0 && starts_group {
            out.push(separator);
        }
        out.push(digit);
    }
    out
}

struct Layout {
    prefix: &'static str,
    suffix: &'static str,
    group: char,
    decimal: char,
    sign: &'static str,
}

impl Layout {
    fn write(&self, value: &Digits, least: usize, indian: bool) -> String {
        let (whole, mut fraction) = value.parts();
        while fraction.len() < least {
            fraction.push('0');
        }
        let mut amount = grouped(&whole, self.group, indian);
        if !fraction.is_empty() {
            amount.push(self.decimal);
            amount.push_str(&fraction);
        }
        let negative = value.negative;
        let sign = if negative { "-" } else { "" };
        if self.sign == AFTER_PREFIX && negative {
            let prefix = self.prefix.trim_end();
            return format!("{prefix}-{amount}{}", self.suffix);
        }
        format!("{sign}{}{amount}{}", self.prefix, self.suffix)
    }
}

const FIRST: &str = "before the symbol";
const AFTER_PREFIX: &str = "after the symbol";

const fn layout(
    prefix: &'static str,
    suffix: &'static str,
    group: char,
    decimal: char,
    sign: &'static str,
) -> Layout {
    Layout {
        prefix,
        suffix,
        group,
        decimal,
        sign,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberFormat(i64);

const PERCENT: i64 = 36;
const RUPEE: i64 = 8;

const FORMATS: [(i64, &str, Layout); 36] = [
    (0, "number", layout("", "", ',', '.', FIRST)),
    (1, "usd", layout("$", "", ',', '.', FIRST)),
    (2, "cad", layout("CA$", "", ',', '.', FIRST)),
    (4, "eur", layout("€", "", '.', ',', AFTER_PREFIX)),
    (5, "gbp", layout("£", "", ',', '.', FIRST)),
    (6, "jpy", layout("¥", "", ',', '.', FIRST)),
    (7, "rub", layout("", " RUB", ' ', ',', FIRST)),
    (RUPEE, "inr", layout("₹", "", ',', '.', FIRST)),
    (9, "krw", layout("₩", "", ',', '.', FIRST)),
    (10, "cny", layout("CN¥", "", ',', '.', FIRST)),
    (11, "brl", layout("R$ ", "", '.', ',', FIRST)),
    (12, "try", layout("TRY ", "", '.', ',', FIRST)),
    (13, "idr", layout("IDR ", "", '.', ',', FIRST)),
    (14, "chf", layout("CHF ", "", '’', '.', AFTER_PREFIX)),
    (15, "hkd", layout("HK$", "", ',', '.', FIRST)),
    (16, "nzd", layout("NZ$", "", ',', '.', FIRST)),
    (17, "sek", layout("", " SEK", ' ', ',', FIRST)),
    (18, "nok", layout("", " NOK", ' ', ',', FIRST)),
    (19, "mxn", layout("MX$", "", ',', '.', FIRST)),
    (20, "zar", layout("ZAR ", "", ' ', ',', FIRST)),
    (21, "twd", layout("NT$", "", ',', '.', FIRST)),
    (22, "dkk", layout("", " DKK", '.', ',', FIRST)),
    (23, "thb", layout("THB ", "", ',', '.', FIRST)),
    (24, "huf", layout("", " HUF", ' ', ',', FIRST)),
    (25, "czk", layout("", " CZK", ' ', ',', FIRST)),
    (26, "ils", layout("", " ₪", ',', '.', FIRST)),
    (27, "clp", layout("CLP ", "", '.', ',', AFTER_PREFIX)),
    (28, "php", layout("₱", "", ',', '.', FIRST)),
    (29, "aed", layout("", " AED", ',', '.', FIRST)),
    (30, "cop", layout("COP ", "", '.', ',', FIRST)),
    (31, "sar", layout("SAR ", "", ',', '.', FIRST)),
    (32, "myr", layout("RM ", "", ',', '.', FIRST)),
    (33, "ron", layout("", " RON", '.', ',', FIRST)),
    (34, "ars", layout("ARS ", "", '.', ',', FIRST)),
    (35, "uyu", layout("UYU ", "", '.', ',', FIRST)),
    (PERCENT, "percent", layout("", "%", ',', '.', FIRST)),
];

impl NumberFormat {
    pub const PLAIN: NumberFormat = NumberFormat(0);

    pub fn from_id(id: i64) -> NumberFormat {
        let known = FORMATS.iter().any(|(known, _, _)| *known == id);
        NumberFormat(if known { id } else { 0 })
    }

    pub fn from_name(name: &str) -> Option<NumberFormat> {
        let name = name.trim().to_lowercase();
        FORMATS
            .iter()
            .find(|(_, known, _)| *known == name)
            .map(|(id, _, _)| NumberFormat(*id))
    }

    pub fn names() -> Vec<&'static str> {
        FORMATS.iter().map(|(_, name, _)| *name).collect()
    }

    pub fn id(self) -> i64 {
        self.0
    }

    pub fn name(self) -> &'static str {
        FORMATS
            .iter()
            .find(|(id, _, _)| *id == self.0)
            .map_or("number", |(_, name, _)| *name)
    }

    pub fn write(self, value: f64) -> String {
        if self == Self::PLAIN || !value.is_finite() {
            return plain_number(value);
        }
        let value = plain_number(value).parse().unwrap_or(value);
        self.write_digits(Digits::of(value))
    }

    pub fn write_text(self, plain: &str) -> String {
        match Digits::read(plain) {
            Some(digits) if self != Self::PLAIN => self.write_digits(digits),
            _ => plain.to_string(),
        }
    }

    fn write_digits(self, digits: Digits) -> String {
        let Some((_, _, layout)) = FORMATS.iter().find(|(id, _, _)| *id == self.0) else {
            return digits.plain();
        };
        let digits = if self.0 == PERCENT {
            digits.times_ten_to(2)
        } else {
            digits
        };
        layout.write(&digits.round(2, Half::AwayFromZero), 0, self.0 == RUPEE)
    }
}

const ENGLISH_SYMBOLS: [(&str, &str); 16] = [
    ("usd", "$"),
    ("eur", "€"),
    ("gbp", "£"),
    ("jpy", "¥"),
    ("cad", "CA$"),
    ("aud", "A$"),
    ("cny", "CN¥"),
    ("inr", "₹"),
    ("krw", "₩"),
    ("brl", "R$"),
    ("mxn", "MX$"),
    ("hkd", "HK$"),
    ("nzd", "NZ$"),
    ("twd", "NT$"),
    ("php", "₱"),
    ("ils", "₪"),
];

const WHOLE_CURRENCIES: [&str; 6] = ["jpy", "krw", "vnd", "clp", "isk", "pyg"];

const ENGLISH: Layout = layout("", "", ',', '.', FIRST);

pub fn with_commas(value: f64, places: Option<usize>) -> String {
    let digits = Digits::of(value).round(places.unwrap_or(10), Half::AwayFromZero);
    ENGLISH.write(&digits, places.unwrap_or(0), false)
}

pub fn percent(value: f64, places: Option<usize>) -> String {
    let digits = Digits::of(value)
        .times_ten_to(2)
        .round(places.unwrap_or(10), Half::AwayFromZero);
    format!("{}%", ENGLISH.write(&digits, places.unwrap_or(0), false))
}

pub fn compact(value: f64, places: Option<usize>) -> String {
    const STEPS: [(i32, &str); 5] = [(0, ""), (3, "K"), (6, "M"), (9, "B"), (12, "T")];
    let digits = Digits::of(value);
    let most = places.unwrap_or(1);
    let steps_below = STEPS
        .iter()
        .rposition(|(power, _)| digits.point > *power)
        .unwrap_or(0);
    let at_step = |step: usize| {
        let scaled = digits.clone().times_ten_to(-STEPS[step].0);
        scaled.round(most, Half::AwayFromZero)
    };
    let mut step = steps_below;
    if at_step(step).point > 3 && step + 1 < STEPS.len() {
        step += 1;
    }
    let amount = ENGLISH.write(&at_step(step), places.unwrap_or(0), false);
    format!("{amount}{}", STEPS[step].1)
}

pub fn money(value: f64, currency: &str, places: Option<usize>) -> Option<String> {
    let currency = currency.to_lowercase();
    if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let places = places.unwrap_or(if WHOLE_CURRENCIES.contains(&currency.as_str()) {
        0
    } else {
        2
    });
    let digits = Digits::of(value).round(places, Half::AwayFromZero);
    let written = ENGLISH.write(&digits, places, false);
    let (sign, amount) = match written.strip_prefix('-') {
        Some(amount) => ("-", amount),
        None => ("", written.as_str()),
    };
    let symbol = ENGLISH_SYMBOLS
        .iter()
        .find(|(known, _)| *known == currency)
        .map_or_else(
            || format!("{} ", currency.to_uppercase()),
            |(_, symbol)| (*symbol).to_string(),
        );
    Some(format!("{sign}{symbol}{amount}"))
}
