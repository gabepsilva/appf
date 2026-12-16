use std::cell::Cell;

use crate::calls;
use crate::fault::{Fault, Outcome, Place};
use crate::order::compare_text;
use crate::time::Clock;
use crate::tree::{Expr, Node, Sign};
use crate::value::{same, Value};

pub const MOST_WORK: usize = 2_000_000;

pub type ValueOfField<'a> = dyn Fn(&str, Place) -> Outcome<Value> + 'a;

pub struct Runner<'a> {
    pub clock: &'a Clock,
    pub row: &'a str,
    pub work: &'a Cell<usize>,
    pub field: &'a ValueOfField<'a>,
    pub names: Vec<(String, Value)>,
}

impl Runner<'_> {
    pub fn charge(&self, amount: usize, place: Place) -> Outcome<()> {
        let work = self.work.get().saturating_add(amount);
        self.work.set(work);
        if work > MOST_WORK {
            return Err(Fault::at(place, "The formula takes too much work"));
        }
        Ok(())
    }

    pub fn value(&mut self, node: &Node) -> Outcome<Value> {
        let place = node.place;
        self.charge(1, place)?;
        Ok(match &node.expr {
            Expr::Number(number) => Value::Number(*number),
            Expr::Text(text) => Value::Text(text.clone()),
            Expr::Boolean(flag) => Value::Boolean(*flag),
            Expr::Field(field) => {
                let value = (self.field)(field, place)?;
                self.charge(value.weight(), place)?;
                value
            }
            Expr::Name(name) => {
                let value = self
                    .names
                    .iter()
                    .rev()
                    .find(|(known, _)| known == name)
                    .map(|(_, value)| value.clone())
                    .ok_or_else(|| Fault::at(place, format!("{name} is not known here")))?;
                self.charge(value.weight(), place)?;
                value
            }
            Expr::List(items) => Value::List(
                items
                    .iter()
                    .map(|item| self.value(item))
                    .collect::<Outcome<_>>()?,
            ),
            Expr::Not(operand) => Value::Boolean(!self.value(operand)?.holds()),
            Expr::Negative(operand) => match self.value(operand)? {
                Value::Nothing => Value::Nothing,
                value => Value::number(-value.as_number(place)?),
            },
            Expr::Choice(test, then, otherwise) => {
                let chosen = if self.value(test)?.holds() {
                    then
                } else {
                    otherwise
                };
                self.value(chosen)?
            }
            Expr::Pair(Sign::And, left, right) => {
                Value::Boolean(self.value(left)?.holds() && self.value(right)?.holds())
            }
            Expr::Pair(Sign::Or, left, right) => {
                Value::Boolean(self.value(left)?.holds() || self.value(right)?.holds())
            }
            Expr::Pair(sign, left, right) => {
                let (left, right) = (self.value(left)?, self.value(right)?);
                self.pair(*sign, &left, &right, place)?
            }
            Expr::Call(name, arguments) => self.call(name, arguments, place)?,
        })
    }

    fn pair(&self, sign: Sign, left: &Value, right: &Value, place: Place) -> Outcome<Value> {
        let numeric = |value: &Value| matches!(value, Value::Number(_) | Value::Nothing);
        let numbers = || Ok::<_, Fault>((left.as_number(place)?, right.as_number(place)?));
        Ok(match sign {
            Sign::Equal => Value::Boolean(same(left, right, self.clock)),
            Sign::Unequal => Value::Boolean(!same(left, right, self.clock)),
            Sign::Add if numeric(left) && numeric(right) => {
                if matches!((left, right), (Value::Nothing, Value::Nothing)) {
                    return Ok(Value::Nothing);
                }
                let (a, b) = numbers()?;
                Value::number(a + b)
            }
            Sign::Add | Sign::Join => {
                let joined = left.as_text(self.clock).into_owned() + &right.as_text(self.clock);
                self.charge(joined.len(), place)?;
                Value::Text(joined)
            }
            Sign::Subtract => numbers().map(|(a, b)| Value::number(a - b))?,
            Sign::Multiply => numbers().map(|(a, b)| Value::number(a * b))?,
            Sign::Divide => numbers().map(|(a, b)| Value::number(a / b))?,
            Sign::Remainder => numbers().map(|(a, b)| Value::number(a % b))?,
            Sign::Power => numbers().map(|(a, b)| Value::number(a.powf(b)))?,
            _ => Value::Boolean(self.in_order(sign, left, right, place)?),
        })
    }

    fn in_order(&self, sign: Sign, left: &Value, right: &Value, place: Place) -> Outcome<bool> {
        let order = match (left, right) {
            (Value::Nothing, _) | (_, Value::Nothing) => return Ok(false),
            (Value::Text(_), _) | (_, Value::Text(_)) => {
                compare_text(&left.as_text(self.clock), &right.as_text(self.clock))
            }
            (Value::Date(a), Value::Date(b)) => {
                self.clock
                    .compare(a.start, b.start, a.with_time || b.with_time)
            }
            _ => left.as_number(place)?.total_cmp(&right.as_number(place)?),
        };
        Ok(match sign {
            Sign::Less => order.is_lt(),
            Sign::LessOrEqual => order.is_le(),
            Sign::Greater => order.is_gt(),
            _ => order.is_ge(),
        })
    }

    fn call(&mut self, name: &str, arguments: &[Node], place: Place) -> Outcome<Value> {
        match (name, arguments) {
            ("if", [test, then, otherwise]) => {
                let chosen = if self.value(test)?.holds() {
                    then
                } else {
                    otherwise
                };
                self.value(chosen)
            }
            ("ifs", _) => {
                let (pairs, rest) = arguments.as_chunks::<2>();
                for [test, then] in pairs {
                    if self.value(test)?.holds() {
                        return self.value(then);
                    }
                }
                match rest {
                    [otherwise] => self.value(otherwise),
                    _ => Ok(Value::Nothing),
                }
            }
            ("and", _) => self.until(arguments, false).map(Value::Boolean),
            ("or", _) => self.until(arguments, true).map(Value::Boolean),
            ("let" | "lets", [pairs @ .., result]) => {
                let before = self.names.len();
                for [name, value] in pairs.as_chunks::<2>().0 {
                    let value = self.value(value)?;
                    if let Expr::Name(name) = &name.expr {
                        self.names.push((name.clone(), value));
                    }
                }
                let value = self.value(result);
                self.names.truncate(before);
                value
            }
            ("map" | "filter" | "find" | "findIndex" | "some" | "every", [items, body]) => {
                let items = self.value(items)?.into_items();
                self.each_item(name, items, body)
            }
            _ => {
                let values: Vec<Value> = arguments
                    .iter()
                    .map(|node| self.value(node))
                    .collect::<Outcome<_>>()?;
                self.charge(values.iter().map(Value::weight).sum(), place)?;
                calls::call(self, name, values, place)
            }
        }
    }

    fn until(&mut self, nodes: &[Node], wanted: bool) -> Outcome<bool> {
        for node in nodes {
            if self.value(node)?.holds() == wanted {
                return Ok(wanted);
            }
        }
        Ok(!wanted)
    }

    fn each_item(&mut self, name: &str, items: Vec<Value>, body: &Node) -> Outcome<Value> {
        let mut kept = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            let before = self.names.len();
            self.charge(item.weight(), body.place)?;
            self.names.push(("current".into(), item.clone()));
            self.names
                .push(("index".into(), Value::Number(index as f64)));
            let result = self.value(body)?;
            self.names.truncate(before);
            match (name, result.holds()) {
                ("map", _) => kept.push(result),
                ("filter", true) => kept.push(item),
                ("find", true) => return Ok(item),
                ("findIndex", true) => return Ok(Value::Number(index as f64)),
                ("some", true) => return Ok(Value::Boolean(true)),
                ("every", false) => return Ok(Value::Boolean(false)),
                _ => {}
            }
        }
        Ok(match name {
            "find" => Value::Nothing,
            "findIndex" => Value::Number(-1.0),
            "some" => Value::Boolean(false),
            "every" => Value::Boolean(true),
            _ => Value::List(kept),
        })
    }
}
