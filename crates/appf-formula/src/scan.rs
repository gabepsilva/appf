use crate::fault::{Fault, Outcome, Place};

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    Text(String),
    Word(String),
    Mark(&'static str),
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lexeme {
    pub token: Token,
    pub place: Place,
    pub start: usize,
    pub end: usize,
}

const MARKS: [&str; 23] = [
    "==", "!=", "<=", ">=", "&&", "||", "(", ")", "[", "]", ",", ".", "?", ":", "+", "-", "*", "/",
    "%", "^", "<", ">", "!",
];

struct Scanner<'a> {
    source: &'a str,
    offset: usize,
    place: Place,
}

impl<'a> Scanner<'a> {
    fn rest(&self) -> &'a str {
        &self.source[self.offset..]
    }

    fn step(&mut self) -> Option<char> {
        let c = self.rest().chars().next()?;
        self.offset += c.len_utf8();
        if c == '\n' {
            self.place = Place {
                line: self.place.line + 1,
                column: 1,
            };
        } else {
            self.place.column += 1;
        }
        Some(c)
    }

    fn step_over(&mut self, bytes: usize) {
        let goal = self.offset + bytes;
        while self.offset < goal && self.step().is_some() {}
    }

    fn skip_gaps(&mut self) -> Outcome<()> {
        loop {
            let rest = self.rest();
            if rest.starts_with([' ', '\t', '\r', '\n']) {
                self.step();
            } else if let Some(inside) = rest.strip_prefix("/*") {
                let Some(close) = inside.find("*/") else {
                    return Err(Fault::at(self.place, "This comment has no closing */"));
                };
                self.step_over(close + 4);
            } else {
                return Ok(());
            }
        }
    }

    fn number(&mut self) -> Outcome<Token> {
        let place = self.place;
        let length = number_length(self.rest());
        let written = &self.rest()[..length];
        let value: f64 = written
            .parse()
            .ok()
            .filter(|value: &f64| value.is_finite())
            .ok_or_else(|| Fault::at(place, format!("{written} is not a number")))?;
        self.step_over(length);
        Ok(Token::Number(value))
    }

    fn text(&mut self, quote: char) -> Outcome<Token> {
        let place = self.place;
        let open = || Fault::at(place, format!("This text has no closing {quote}"));
        self.step();
        let mut value = String::new();
        loop {
            match self.step().ok_or_else(open)? {
                c if c == quote => return Ok(Token::Text(value)),
                '\\' => match self.step().ok_or_else(open)? {
                    'n' => value.push('\n'),
                    't' => value.push('\t'),
                    'r' => value.push('\r'),
                    c @ ('\\' | '"' | '\'') => value.push(c),
                    other => value.extend(['\\', other]),
                },
                c => value.push(c),
            }
        }
    }

    fn next(&mut self) -> Outcome<Lexeme> {
        self.skip_gaps()?;
        let (place, start) = (self.place, self.offset);
        let rest = self.rest();
        let token = match rest.chars().next() {
            None => Token::End,
            Some(_) if number_length(rest) > 0 => self.number()?,
            Some(quote @ ('"' | '\'')) => self.text(quote)?,
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let length = rest
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(rest.len());
                self.step_over(length);
                Token::Word(rest[..length].to_string())
            }
            Some(c) => {
                let mark = MARKS
                    .iter()
                    .find(|mark| rest.starts_with(**mark))
                    .ok_or_else(|| Fault::at(place, format!("{c:?} has no meaning here")))?;
                self.step_over(mark.len());
                Token::Mark(mark)
            }
        };
        Ok(Lexeme {
            token,
            place,
            start,
            end: self.offset,
        })
    }
}

fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

fn number_length(text: &str) -> usize {
    let whole = digits(text);
    let mut length = whole;
    if let Some(after) = text[whole..].strip_prefix('.') {
        let fraction = digits(after);
        if whole + fraction == 0 {
            return 0;
        }
        length += 1 + fraction;
    }
    if length == 0 {
        return 0;
    }
    if let Some(after) = text[length..].strip_prefix(['e', 'E']) {
        let sign = usize::from(after.starts_with(['+', '-']));
        let exponent = digits(&after[sign..]);
        if exponent > 0 {
            length += 1 + sign + exponent;
        }
    }
    length
}

fn scanner(source: &str) -> Scanner<'_> {
    Scanner {
        source,
        offset: 0,
        place: Place { line: 1, column: 1 },
    }
}

pub fn scan(source: &str) -> Outcome<Vec<Lexeme>> {
    let mut scanner = scanner(source);
    let mut found = Vec::new();
    loop {
        let lexeme = scanner.next()?;
        let done = lexeme.token == Token::End;
        found.push(lexeme);
        if done {
            return Ok(found);
        }
    }
}

pub fn scan_what_is_readable(source: &str) -> Vec<Lexeme> {
    let mut scanner = scanner(source);
    let mut found = Vec::new();
    while let Ok(lexeme) = scanner.next() {
        if lexeme.token == Token::End {
            break;
        }
        found.push(lexeme);
    }
    found
}
