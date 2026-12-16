use crate::fault::{Fault, Outcome, Place};
use crate::kind::Kind;
use crate::tree::{Expr, Node, Sign};

#[derive(Clone, Copy)]
enum Want {
    Any,
    Text,
    Number,
    Boolean,
    Date,
    List,
    TextOrList,
    NumberOrNumbers,
}

impl Want {
    fn kinds(self) -> Vec<Kind> {
        match self {
            Want::Any => vec![Kind::Unknown],
            Want::Text => vec![Kind::Text],
            Want::Number => vec![Kind::Number],
            Want::Boolean => vec![Kind::Boolean],
            Want::Date => vec![Kind::Date],
            Want::List => vec![Kind::list_of(Kind::Unknown)],
            Want::TextOrList => vec![Kind::Text, Kind::list_of(Kind::Unknown)],
            Want::NumberOrNumbers => vec![Kind::Number, Kind::list_of(Kind::Number)],
        }
    }
}

#[derive(Clone, Copy)]
enum Give {
    Text,
    Texts,
    Number,
    Boolean,
    Date,
    Item,
    SameList,
    InnerList,
    JoinedList,
    NothingOrBoolean,
}

struct Shape {
    needed: &'static [Want],
    optional: &'static [Want],
    repeated: Option<Want>,
    give: Give,
}

const fn shape(needed: &'static [Want], give: Give) -> Shape {
    Shape {
        needed,
        optional: &[],
        repeated: None,
        give,
    }
}

const fn with_optional(shape: Shape, optional: &'static [Want]) -> Shape {
    Shape { optional, ..shape }
}

const fn with_more(shape: Shape, repeated: Want) -> Shape {
    Shape {
        repeated: Some(repeated),
        ..shape
    }
}

fn shape_of(name: &str) -> Option<Shape> {
    use Want as W;
    Some(match name {
        "length" => shape(&[W::TextOrList], Give::Number),
        "substring" => with_optional(shape(&[W::Text, W::Number], Give::Text), &[W::Number]),
        "contains" | "test" => shape(&[W::Text, W::Text], Give::Boolean),
        "match" | "split" => shape(&[W::Text, W::Text], Give::Texts),
        "replace" | "replaceAll" => shape(&[W::Text, W::Text, W::Text], Give::Text),
        "lower" | "upper" | "trim" => shape(&[W::Text], Give::Text),
        "repeat" => shape(&[W::Text, W::Number], Give::Text),
        "style" | "unstyle" => with_more(shape(&[W::Text], Give::Text), W::Text),
        "join" => shape(&[W::List, W::Text], Give::Text),
        "format" => shape(&[W::Any], Give::Text),
        "toNumber" => shape(&[W::Any], Give::Number),
        "add" | "subtract" | "multiply" | "divide" | "mod" | "pow" => {
            shape(&[W::Number, W::Number], Give::Number)
        }
        "abs" | "ceil" | "floor" | "sqrt" | "cbrt" | "exp" | "ln" | "log10" | "log2" | "sign" => {
            shape(&[W::Number], Give::Number)
        }
        "round" => with_optional(shape(&[W::Number], Give::Number), &[W::Number]),
        "min" | "max" | "sum" | "mean" | "median" => {
            with_more(shape(&[], Give::Number), W::NumberOrNumbers)
        }
        "pi" | "e" => shape(&[], Give::Number),
        "formatNumber" => with_optional(shape(&[W::Number, W::Text], Give::Text), &[W::Number]),
        "now" | "today" => shape(&[], Give::Date),
        "timestamp" | "minute" | "hour" | "day" | "date" | "week" | "month" | "year" => {
            shape(&[W::Date], Give::Number)
        }
        "fromTimestamp" => shape(&[W::Number], Give::Date),
        "dateAdd" | "dateSubtract" => shape(&[W::Date, W::Number, W::Text], Give::Date),
        "dateBetween" => shape(&[W::Date, W::Date, W::Text], Give::Number),
        "dateRange" => shape(&[W::Date, W::Date], Give::Date),
        "dateStart" | "dateEnd" => shape(&[W::Date], Give::Date),
        "parseDate" => shape(&[W::Text], Give::Date),
        "formatDate" => shape(&[W::Date, W::Text], Give::Text),
        "at" => shape(&[W::List, W::Number], Give::Item),
        "first" | "last" => shape(&[W::List], Give::Item),
        "slice" => with_optional(shape(&[W::List, W::Number], Give::SameList), &[W::Number]),
        "concat" => with_more(shape(&[], Give::JoinedList), W::Any),
        "sort" | "reverse" | "unique" => shape(&[W::List], Give::SameList),
        "includes" => shape(&[W::List, W::Any], Give::Boolean),
        "flat" => shape(&[W::List], Give::InnerList),
        "id" => shape(&[], Give::Text),
        "empty" => with_optional(shape(&[], Give::NothingOrBoolean), &[W::Any]),
        "equal" | "unequal" => shape(&[W::Any, W::Any], Give::Boolean),
        "not" => shape(&[W::Boolean], Give::Boolean),
        _ => return None,
    })
}

fn result_of(give: Give, given: &[Kind]) -> Kind {
    let first = || given.first().map_or(Kind::Unknown, Kind::item);
    match give {
        Give::Text => Kind::Text,
        Give::Texts => Kind::list_of(Kind::Text),
        Give::Number => Kind::Number,
        Give::Boolean => Kind::Boolean,
        Give::Date => Kind::Date,
        Give::Item => first(),
        Give::SameList => Kind::list_of(first()),
        Give::InnerList => Kind::list_of(first().item()),
        Give::JoinedList => Kind::list_of(
            given
                .iter()
                .map(Kind::item)
                .try_fold(Kind::Nothing, |all, item| all.merge(&item))
                .unwrap_or(Kind::Unknown),
        ),
        Give::NothingOrBoolean if given.is_empty() => Kind::Nothing,
        Give::NothingOrBoolean => Kind::Boolean,
    }
}

fn wrong_count(name: &str, place: Place, least: usize, most: Option<usize>) -> Fault {
    let wanted = match most {
        None => format!("{least} or more"),
        Some(most) if most == least => least.to_string(),
        Some(most) => format!("{least} to {most}"),
    };
    let word = if wanted == "1" { "value" } else { "values" };
    Fault::at(place, format!("{name}() takes {wanted} {word}"))
}

fn wants(what: &str, wanted: &[Kind], given: &Kind, place: Place) -> Outcome<()> {
    if wanted.iter().any(|kind| kind.fits(given)) {
        return Ok(());
    }
    let wanted: Vec<String> = wanted.iter().map(Kind::to_string).collect();
    Err(Fault::at(
        place,
        format!("{what} takes {}, not {given}", wanted.join(" or ")),
    ))
}

pub type KindOfField<'a> = dyn FnMut(&str, Place) -> Outcome<Kind> + 'a;

pub struct Checker<'a, 'b> {
    pub field: &'a mut KindOfField<'b>,
    pub names: Vec<(String, Kind)>,
}

impl Checker<'_, '_> {
    pub fn kind(&mut self, node: &mut Node) -> Outcome<Kind> {
        let place = node.place;
        match &mut node.expr {
            Expr::Number(_) => Ok(Kind::Number),
            Expr::Text(_) => Ok(Kind::Text),
            Expr::Boolean(_) => Ok(Kind::Boolean),
            Expr::Field(field) => (self.field)(field, place),
            Expr::Name(name) => self
                .names
                .iter()
                .rev()
                .find(|(known, _)| known == name)
                .map(|(_, kind)| kind.clone())
                .ok_or_else(|| Fault::at(place, format!("{name} is not known here"))),
            Expr::List(items) => Ok(Kind::list_of(self.one_kind(items, "The items of a list")?)),
            Expr::Not(operand) => {
                self.kind(operand)?;
                Ok(Kind::Boolean)
            }
            Expr::Negative(operand) => {
                let kind = self.kind(operand)?;
                wants("-", &[Kind::Number], &kind, operand.place)?;
                Ok(Kind::Number)
            }
            Expr::Pair(sign, left, right) => {
                let kinds = (self.kind(left)?, self.kind(right)?);
                let (sign, kind) = pair_kind(*sign, kinds, [left.place, right.place], place)?;
                if let Expr::Pair(stored, _, _) = &mut node.expr {
                    *stored = sign;
                }
                Ok(kind)
            }
            Expr::Choice(test, then, otherwise) => {
                self.condition(test, "The part before ?")?;
                let (a, b) = (self.kind(then)?, self.kind(otherwise)?);
                a.merge(&b).ok_or_else(|| {
                    Fault::at(
                        otherwise.place,
                        format!("Both results of ? : are of one kind, not {a} and {b}"),
                    )
                })
            }
            Expr::Call(name, arguments) => {
                let name = name.clone();
                self.call(&name, arguments, place)
            }
        }
    }

    fn condition(&mut self, node: &mut Node, what: &str) -> Outcome<()> {
        let kind = self.kind(node)?;
        wants(what, &[Kind::Boolean], &kind, node.place)
    }

    fn one_kind<'n>(
        &mut self,
        nodes: impl IntoIterator<Item = &'n mut Node>,
        what: &str,
    ) -> Outcome<Kind> {
        let mut all = Kind::Nothing;
        for node in nodes {
            let kind = self.kind(node)?;
            all = all.merge(&kind).ok_or_else(|| {
                Fault::at(
                    node.place,
                    format!("{what} are of one kind, not {all} and {kind}"),
                )
            })?;
        }
        Ok(all)
    }

    fn with_names<T>(
        &mut self,
        names: Vec<(String, Kind)>,
        work: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let before = self.names.len();
        self.names.extend(names);
        let result = work(self);
        self.names.truncate(before);
        result
    }

    fn call(&mut self, name: &str, arguments: &mut [Node], place: Place) -> Outcome<Kind> {
        match name {
            "if" => {
                let [test, then, otherwise] = arguments else {
                    return Err(wrong_count(name, place, 3, Some(3)));
                };
                self.condition(test, "The condition of if()")?;
                self.one_kind([then, otherwise], "The results of if()")
            }
            "ifs" => {
                if arguments.len() < 2 {
                    return Err(wrong_count(name, place, 2, None));
                }
                let last_result = arguments.len() - 1;
                let mut results = Vec::new();
                for (index, node) in arguments.iter_mut().enumerate() {
                    if index % 2 == 0 && index != last_result {
                        self.condition(node, "A condition of ifs()")?;
                    } else {
                        results.push(node);
                    }
                }
                self.one_kind(results, "The results of ifs()")
            }
            "and" | "or" => {
                if arguments.is_empty() {
                    return Err(wrong_count(name, place, 1, None));
                }
                for node in arguments {
                    self.condition(node, &format!("{name}()"))?;
                }
                Ok(Kind::Boolean)
            }
            "let" if arguments.len() != 3 => Err(wrong_count(name, place, 3, Some(3))),
            "lets" if arguments.len() < 3 || arguments.len().is_multiple_of(2) => Err(Fault::at(
                place,
                "lets() takes pairs of a name and a value, and then one result",
            )),
            "let" | "lets" => self.named_values(name, arguments),
            "map" | "filter" | "find" | "findIndex" | "some" | "every" => {
                let [items, body] = arguments else {
                    return Err(wrong_count(name, place, 2, Some(2)));
                };
                self.each_item(name, items, body)
            }
            _ => self.plain_call(name, arguments, place),
        }
    }

    fn named_values(&mut self, function: &str, arguments: &mut [Node]) -> Outcome<Kind> {
        let before = self.names.len();
        let Some((result, pairs)) = arguments.split_last_mut() else {
            return Ok(Kind::Unknown);
        };
        for pair in pairs.chunks_mut(2) {
            let [name, value] = pair else { continue };
            let Expr::Name(name) = &name.expr else {
                self.names.truncate(before);
                return Err(Fault::at(
                    name.place,
                    format!("{function}() takes a name without quotes before each value"),
                ));
            };
            let name = name.clone();
            let kind = self.kind(value)?;
            self.names.push((name, kind));
        }
        let kind = self.kind(result);
        self.names.truncate(before);
        kind
    }

    fn each_item(&mut self, name: &str, items: &mut Node, body: &mut Node) -> Outcome<Kind> {
        let list = self.kind(items)?;
        wants(
            &format!("{name}()"),
            &Want::List.kinds(),
            &list,
            items.place,
        )?;
        let names = vec![
            ("current".to_string(), list.item()),
            ("index".to_string(), Kind::Number),
        ];
        let result = self.with_names(names, |inner| inner.kind(body))?;
        if name == "map" {
            return Ok(Kind::list_of(result));
        }
        let what = format!("The condition of {name}()");
        wants(&what, &[Kind::Boolean], &result, body.place)?;
        Ok(match name {
            "filter" => Kind::list_of(list.item()),
            "find" => list.item(),
            "findIndex" => Kind::Number,
            _ => Kind::Boolean,
        })
    }

    fn plain_call(&mut self, name: &str, arguments: &mut [Node], place: Place) -> Outcome<Kind> {
        let shape = shape_of(name)
            .ok_or_else(|| Fault::at(place, format!("There is no function {name}()")))?;
        let least = shape.needed.len();
        let named = least + shape.optional.len();
        let most = shape.repeated.is_none().then_some(named);
        if arguments.len() < least || most.is_some_and(|most| arguments.len() > most) {
            return Err(wrong_count(name, place, least, most));
        }
        let wanted = shape
            .needed
            .iter()
            .chain(shape.optional)
            .copied()
            .chain(std::iter::repeat_n(
                shape.repeated.unwrap_or(Want::Any),
                arguments.len().saturating_sub(named),
            ));
        let mut given = Vec::with_capacity(arguments.len());
        for (node, want) in arguments.iter_mut().zip(wanted) {
            let kind = self.kind(node)?;
            wants(&format!("{name}()"), &want.kinds(), &kind, node.place)?;
            given.push(kind);
        }
        Ok(result_of(shape.give, &given))
    }
}

fn pair_kind(
    sign: Sign,
    (left, right): (Kind, Kind),
    places: [Place; 2],
    place: Place,
) -> Outcome<(Sign, Kind)> {
    let each = |wanted: Kind| {
        let wanted = [wanted];
        wants(sign.written(), &wanted, &left, places[0])?;
        wants(sign.written(), &wanted, &right, places[1])
    };
    let mixed = || {
        Err(Fault::at(
            place,
            format!(
                "{} compares two values of one kind, not {left} and {right}",
                sign.written()
            ),
        ))
    };
    match sign {
        Sign::Add | Sign::Join => {
            let numbers = Kind::Number.fits(&left) && Kind::Number.fits(&right);
            Ok(if numbers {
                (Sign::Add, Kind::Number)
            } else {
                (Sign::Join, Kind::Text)
            })
        }
        Sign::And | Sign::Or => {
            each(Kind::Boolean)?;
            Ok((sign, Kind::Boolean))
        }
        Sign::Equal | Sign::Unequal if left.fits(&right) => Ok((sign, Kind::Boolean)),
        Sign::Equal | Sign::Unequal => mixed(),
        _ if sign.orders() => {
            let has_order = |kind: &Kind| {
                [Kind::Number, Kind::Text, Kind::Date]
                    .iter()
                    .any(|known| known.fits(kind))
            };
            if has_order(&left) && has_order(&right) && left.fits(&right) {
                Ok((sign, Kind::Boolean))
            } else {
                mixed()
            }
        }
        _ => {
            each(Kind::Number)?;
            Ok((sign, Kind::Number))
        }
    }
}
