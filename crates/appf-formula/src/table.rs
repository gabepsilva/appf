use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use crate::check::Checker;
use crate::fault::{Fault, Outcome, Place};
use crate::kind::Kind;
use crate::parse::parse;
use crate::references::rewrite;
use crate::run::Runner;
use crate::time::Clock;
use crate::tree::Node;
use crate::value::Value;

const DEEPEST_CHAIN: usize = 15;

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Plain(Kind),
    Formula(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub id: String,
    pub name: String,
    pub content: Content,
}

#[derive(Debug, Clone)]
pub struct Formula {
    root: Option<Node>,
    pub kind: Kind,
    chain: usize,
}

#[derive(Debug)]
pub struct Table {
    columns: Vec<Column>,
    formulas: HashMap<String, Outcome<Formula>>,
}

struct Reading<'a> {
    row: &'a str,
    clock: &'a Clock,
    cell: &'a dyn Fn(&Column) -> Value,
    known: RefCell<HashMap<String, Value>>,
    work: Cell<usize>,
}

impl Table {
    pub fn new(columns: Vec<Column>) -> Table {
        let mut table = Table {
            columns,
            formulas: HashMap::new(),
        };
        let ids: Vec<String> = table
            .columns
            .iter()
            .filter(|column| matches!(column.content, Content::Formula(_)))
            .map(|column| column.id.clone())
            .collect();
        for id in ids {
            let _ = table.prepare(&id, &mut Vec::new());
        }
        table
    }

    pub fn column(&self, reference: &str) -> Option<&Column> {
        let by = |matches: &dyn Fn(&Column) -> bool| self.columns.iter().find(|c| matches(c));
        by(&|column| column.id == reference).or_else(|| by(&|column| column.name == reference))
    }

    pub fn formula(&self, column_id: &str) -> Option<&Outcome<Formula>> {
        self.formulas.get(column_id)
    }

    pub fn with_ids(&self, source: &str) -> String {
        rewrite(source, |name| {
            self.column(name).map(|column| column.id.clone())
        })
    }

    pub fn columns_in(&self, source: &str) -> Vec<String> {
        let used = RefCell::new(Vec::new());
        rewrite(source, |name| {
            let id = self.column(name)?.id.clone();
            used.borrow_mut().push(id);
            None
        });
        used.into_inner()
    }

    pub fn with_names(&self, source: &str) -> String {
        rewrite(source, |id| {
            let column = self.columns.iter().find(|column| column.id == id)?;
            let found_by_name = self.column(&column.name)?;
            (found_by_name.id == column.id).then(|| column.name.clone())
        })
    }

    fn prepare(&mut self, id: &str, above: &mut Vec<String>) -> Outcome<Formula> {
        if let Some(done) = self.formulas.get(id) {
            return done.clone();
        }
        let Some(Column {
            content: Content::Formula(source),
            ..
        }) = self.column(id)
        else {
            return Err(Fault {
                message: format!("There is no formula field {id}"),
                place: None,
            });
        };
        let source = source.clone();
        above.push(id.to_string());
        let formula = self.compile_below(&source, above);
        above.pop();
        self.formulas.insert(id.to_string(), formula.clone());
        formula
    }

    pub fn compile(&mut self, source: &str, owner: Option<&str>) -> Outcome<Formula> {
        let mut above = owner.map(str::to_string).into_iter().collect();
        self.compile_below(source, &mut above)
    }

    fn compile_below(&mut self, source: &str, above: &mut Vec<String>) -> Outcome<Formula> {
        if source.trim().is_empty() {
            return Ok(Formula {
                root: None,
                kind: Kind::Nothing,
                chain: 1,
            });
        }
        let mut root = parse(source)?;
        let mut longest = 0;
        let mut field = |reference: &str, place: Place| {
            let Some(column) = self.column(reference) else {
                return Err(Fault::at(place, format!("There is no field {reference:?}")));
            };
            let (id, name) = (column.id.clone(), column.name.clone());
            if let Content::Plain(kind) = &column.content {
                return Ok(kind.clone());
            }
            if above.contains(&id) {
                return Err(Fault::at(
                    place,
                    format!("The field {name:?} would use its own value"),
                ));
            }
            let used = self.prepare(&id, above).map_err(|fault| {
                Fault::at(
                    place,
                    format!("The formula of the field {name:?} has a fault: {fault}"),
                )
            })?;
            longest = longest.max(used.chain);
            if longest >= DEEPEST_CHAIN {
                return Err(Fault::at(
                    place,
                    format!("More than {DEEPEST_CHAIN} formulas use each other in a row"),
                ));
            }
            Ok(used.kind)
        };
        let kind = Checker {
            field: &mut field,
            names: Vec::new(),
        }
        .kind(&mut root)?;
        Ok(Formula {
            root: Some(root),
            kind,
            chain: longest + 1,
        })
    }

    pub fn calculate(
        &self,
        formula: &Formula,
        row: &str,
        clock: &Clock,
        cell: &dyn Fn(&Column) -> Value,
    ) -> Outcome<Value> {
        self.run(
            formula,
            &Reading {
                row,
                clock,
                cell,
                known: RefCell::default(),
                work: Cell::new(0),
            },
        )
    }

    fn run(&self, formula: &Formula, reading: &Reading) -> Outcome<Value> {
        let Some(root) = &formula.root else {
            return Ok(Value::Nothing);
        };
        let field = |reference: &str, place: Place| self.read(reference, place, reading);
        Runner {
            clock: reading.clock,
            row: reading.row,
            work: &reading.work,
            field: &field,
            names: Vec::new(),
        }
        .value(root)
    }

    fn read(&self, reference: &str, place: Place, reading: &Reading) -> Outcome<Value> {
        let column = self
            .column(reference)
            .ok_or_else(|| Fault::at(place, format!("There is no field {reference:?}")))?;
        if let Some(value) = reading.known.borrow().get(&column.id) {
            return Ok(value.clone());
        }
        let value = match self.formulas.get(&column.id) {
            None => (reading.cell)(column),
            Some(formula) => formula
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|formula| self.run(formula, reading))
                .map_err(|fault| {
                    Fault::at(
                        place,
                        format!("The field {:?} has no value: {fault}", column.name),
                    )
                })?,
        };
        reading
            .known
            .borrow_mut()
            .insert(column.id.clone(), value.clone());
        Ok(value)
    }
}
