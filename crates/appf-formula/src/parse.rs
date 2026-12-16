use crate::fault::{Fault, Outcome, Place};
use crate::scan::{scan, Lexeme, Token};
use crate::tree::{Expr, Node, Sign};

const CHOICE: u8 = 1;
const POWER: u8 = 8;
const PREFIX: u8 = 9;
const DEEPEST_NESTING: usize = 200;

fn sign_of(token: &Token) -> Option<(Sign, u8)> {
    let written = match token {
        Token::Mark(mark) => mark,
        Token::Word(word) if word == "and" || word == "or" => word.as_str(),
        _ => return None,
    };
    Some(match written {
        "or" | "||" => (Sign::Or, 2),
        "and" | "&&" => (Sign::And, 3),
        "==" => (Sign::Equal, 4),
        "!=" => (Sign::Unequal, 4),
        "<" => (Sign::Less, 5),
        "<=" => (Sign::LessOrEqual, 5),
        ">" => (Sign::Greater, 5),
        ">=" => (Sign::GreaterOrEqual, 5),
        "+" => (Sign::Add, 6),
        "-" => (Sign::Subtract, 6),
        "*" => (Sign::Multiply, 7),
        "/" => (Sign::Divide, 7),
        "%" => (Sign::Remainder, 7),
        "^" => (Sign::Power, POWER),
        _ => return None,
    })
}

fn shown(token: &Token) -> String {
    match token {
        Token::Number(value) => value.to_string(),
        Token::Text(text) => format!("{text:?}"),
        Token::Word(word) => word.clone(),
        Token::Mark(mark) => (*mark).to_string(),
        Token::End => "the end of the formula".to_string(),
    }
}

struct Reader {
    lexemes: Vec<Lexeme>,
    next: usize,
    nesting: usize,
}

impl Reader {
    fn here(&self) -> &Lexeme {
        &self.lexemes[self.next]
    }

    fn take(&mut self) -> Lexeme {
        let lexeme = self.lexemes[self.next].clone();
        if lexeme.token != Token::End {
            self.next += 1;
        }
        lexeme
    }

    fn take_mark(&mut self, mark: &str) -> bool {
        let found = matches!(&self.here().token, Token::Mark(here) if *here == mark);
        if found {
            self.next += 1;
        }
        found
    }

    fn expect(&mut self, mark: &str) -> Outcome<()> {
        if self.take_mark(mark) {
            return Ok(());
        }
        let here = self.here();
        Err(Fault::at(
            here.place,
            format!("Expected {mark} but found {}", shown(&here.token)),
        ))
    }

    fn expression(&mut self, weakest: u8) -> Outcome<Node> {
        self.nesting += 1;
        if self.nesting > DEEPEST_NESTING {
            return Err(Fault::at(
                self.here().place,
                "The formula is nested too deeply",
            ));
        }
        let mut left = self.prefixed()?;
        loop {
            let place = left.place;
            if weakest <= CHOICE && self.take_mark("?") {
                let then = self.expression(CHOICE)?;
                self.expect(":")?;
                let otherwise = self.expression(CHOICE)?;
                left = Node::new(
                    place,
                    Expr::Choice(Box::new(left), Box::new(then), Box::new(otherwise)),
                );
                continue;
            }
            let Some((sign, strength)) = sign_of(&self.here().token) else {
                break;
            };
            if strength < weakest {
                break;
            }
            self.take();
            let right = self.expression(if strength == POWER {
                strength
            } else {
                strength + 1
            })?;
            let next = self.here();
            if sign.compares() && sign_of(&next.token).is_some_and(|(sign, _)| sign.compares()) {
                return Err(Fault::at(
                    next.place,
                    "Two comparisons in a row: join them with \"and\"",
                ));
            }
            left = Node::new(place, Expr::Pair(sign, Box::new(left), Box::new(right)));
        }
        self.nesting -= 1;
        Ok(left)
    }

    fn prefixed(&mut self) -> Outcome<Node> {
        let place = self.here().place;
        let negates = matches!(&self.here().token, Token::Word(word) if word == "not");
        if negates {
            self.take();
        }
        if negates || self.take_mark("!") {
            let operand = self.expression(PREFIX)?;
            return Ok(Node::new(place, Expr::Not(Box::new(operand))));
        }
        if self.take_mark("-") {
            let operand = self.expression(PREFIX)?;
            return Ok(Node::new(place, Expr::Negative(Box::new(operand))));
        }
        let mut node = self.single()?;
        while self.take_mark(".") {
            let lexeme = self.take();
            let Token::Word(name) = lexeme.token else {
                return Err(Fault::at(
                    lexeme.place,
                    "Expected the name of a function after the dot",
                ));
            };
            let place = node.place;
            let mut arguments = vec![node];
            if self.take_mark("(") {
                arguments.extend(self.items(")")?);
            }
            node = Node::new(place, Expr::Call(name, arguments));
        }
        Ok(node)
    }

    fn items(&mut self, close: &str) -> Outcome<Vec<Node>> {
        let mut found = Vec::new();
        if self.take_mark(close) {
            return Ok(found);
        }
        loop {
            found.push(self.expression(0)?);
            if !self.take_mark(",") {
                self.expect(close)?;
                return Ok(found);
            }
        }
    }

    fn word(&mut self, place: Place, word: String) -> Outcome<Expr> {
        if word == "true" || word == "false" {
            return Ok(Expr::Boolean(word == "true"));
        }
        if !self.take_mark("(") {
            return Ok(Expr::Name(word));
        }
        let mut arguments = self.items(")")?;
        if word != "prop" {
            return Ok(Expr::Call(word, arguments));
        }
        match (arguments.pop().map(|node| node.expr), arguments.is_empty()) {
            (Some(Expr::Text(field)), true) => Ok(Expr::Field(field)),
            _ => Err(Fault::at(
                place,
                "prop() takes one field name in quotes, such as prop(\"Price\")",
            )),
        }
    }

    fn single(&mut self) -> Outcome<Node> {
        let lexeme = self.take();
        let place = lexeme.place;
        let expr = match lexeme.token {
            Token::Number(value) => Expr::Number(value),
            Token::Text(text) => Expr::Text(text),
            Token::Word(word) => self.word(place, word)?,
            Token::Mark("(") => {
                let inner = self.expression(0)?;
                self.expect(")")?;
                return Ok(inner);
            }
            Token::Mark("[") => Expr::List(self.items("]")?),
            Token::End if self.next == 0 => return Err(Fault::at(place, "The formula is empty")),
            other => {
                return Err(Fault::at(
                    place,
                    format!("Expected a value but found {}", shown(&other)),
                ))
            }
        };
        Ok(Node::new(place, expr))
    }
}

pub fn parse(source: &str) -> Outcome<Node> {
    let mut reader = Reader {
        lexemes: scan(source)?,
        next: 0,
        nesting: 0,
    };
    let root = reader.expression(0)?;
    let rest = reader.here();
    if rest.token != Token::End {
        return Err(Fault::at(
            rest.place,
            format!(
                "Expected the end of the formula but found {}",
                shown(&rest.token)
            ),
        ));
    }
    Ok(root)
}
