use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use appf_core::collab::{doc_from_state, on_decode_thread};
use appf_core::collab_edit::*;
use appf_core::collab_fields::{
    row_json, DatabaseField, FIELD_DATE_STYLE_KEYS, FIELD_TIME_STYLE_KEYS,
};
use appf_core::{Ctx, Error, Result};
use appf_formula::{
    plain_number, Clock, Column, Content, DateStyle, DateValue, Table, TimeStyle,
    Value as FormulaValue,
};
use futures::stream::{self, StreamExt, TryStreamExt};
use serde_json::{json, Value};

use crate::held::{
    is_of_another_type, names_of, number_format, select_options, text_of_tasks, CellReader, Held,
    SelectOption,
};
use crate::open::OpenDatabase;
use crate::rollup::{roll_up, Calculation};
use crate::values::{content_of, first_number_in, formula_source, number_in, text_in};

const ROWS_PER_REQUEST: usize = 100;
const REQUESTS_AT_ONCE: usize = 4;
const ANONYMOUS: &str = "00000000-0000-0000-0000-000000000000";

#[derive(Debug, Clone, PartialEq)]
pub enum Meaning {
    Nothing,
    Text,
    Number(f64),
    Check(bool),
    Date(DateValue),
    Options(Vec<String>),
    Tasks(f64),
    People(Vec<String>),
    Rows(Vec<String>),
    Files(usize),
    List(Vec<Answer>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub text: String,
    pub meaning: Meaning,
    pub fault: Option<String>,
}

impl Answer {
    pub fn new(text: impl Into<String>, meaning: Meaning) -> Answer {
        Answer {
            text: text.into(),
            meaning,
            fault: None,
        }
    }

    pub fn nothing() -> Answer {
        Answer::new("", Meaning::Nothing)
    }

    fn fault(message: impl Into<String>) -> Answer {
        Answer {
            fault: Some(message.into()),
            ..Answer::nothing()
        }
    }
}

struct Member {
    id: String,
    uid: String,
    name: String,
}

pub struct Sheet {
    pub fields: Vec<DatabaseField>,
    rows: HashMap<String, Value>,
    live_rows: Option<HashSet<String>>,
    table: Table,
}

impl Sheet {
    pub fn field(&self, id: &str) -> Option<&DatabaseField> {
        self.fields.iter().find(|field| field.id == id)
    }

    fn primary(&self) -> Option<&DatabaseField> {
        self.fields.iter().find(|field| field.primary)
    }

    fn still_has(&self, row: &str) -> bool {
        self.live_rows
            .as_ref()
            .is_none_or(|live| live.contains(row))
    }
}

pub struct Book {
    clock: Clock,
    sheets: HashMap<String, Sheet>,
    members: Vec<Member>,
    day: DateStyle,
    time: TimeStyle,
}

type Place = (String, String, String);

fn table_of(fields: &[DatabaseField]) -> Table {
    Table::new(
        fields
            .iter()
            .map(|field| Column {
                id: field.id.clone(),
                name: field.name.clone(),
                content: content_of(field),
            })
            .collect(),
    )
}

pub fn formula_with_names(fields: &[DatabaseField], source: &str) -> String {
    table_of(fields).with_names(source)
}

pub fn result_kind(fields: &[DatabaseField], field_id: &str) -> Option<appf_formula::Kind> {
    match table_of(fields).formula(field_id)? {
        Ok(formula) => Some(formula.kind.clone()),
        Err(_) => None,
    }
}

fn related_database(field: &DatabaseField) -> Option<&str> {
    let id = text_in(&field.option, "database_id");
    (field.field_type == FIELD_TYPE_RELATION && !id.is_empty()).then_some(id)
}

fn needs_people(field_type: i64) -> bool {
    matches!(
        field_type,
        FIELD_TYPE_PERSON | FIELD_TYPE_CREATED_BY | FIELD_TYPE_LAST_EDITED_BY
    )
}

struct Loader<'a> {
    ctx: &'a Ctx,
    ws: &'a str,
    sheets: HashMap<String, Sheet>,
    needed: HashSet<(String, String)>,
}

impl<'a> Loader<'a> {
    async fn need_sheet(&mut self, db: &str) -> Result<()> {
        if !self.sheets.contains_key(db) {
            let open = OpenDatabase::open(self.ctx, self.ws, db).await?;
            self.add(open);
        }
        Ok(())
    }

    fn add(&mut self, open: OpenDatabase<'a>) {
        let live_rows = (!open.views.is_empty()).then(|| open.row_ids().into_iter().collect());
        self.sheets.insert(
            open.id,
            Sheet {
                table: table_of(&open.fields),
                live_rows,
                fields: open.fields,
                rows: HashMap::new(),
            },
        );
    }

    async fn need(&mut self, db: &str, field_ids: &[String]) -> Result<()> {
        let mut waiting: Vec<(String, String)> = field_ids
            .iter()
            .map(|id| (db.to_string(), id.clone()))
            .collect();
        while let Some((db, field_id)) = waiting.pop() {
            if !self.needed.insert((db.clone(), field_id.clone())) {
                continue;
            }
            self.need_sheet(&db).await?;
            let Some(sheet) = self.sheets.get(&db) else {
                continue;
            };
            let Some(field) = sheet.field(&field_id) else {
                continue;
            };
            match field.field_type {
                FIELD_TYPE_FORMULA => {
                    let source = formula_source(&field.option);
                    for used in sheet.table.columns_in(&source) {
                        waiting.push((db.clone(), used));
                    }
                }
                FIELD_TYPE_RELATION => {
                    if let Some(related) = related_database(field).map(str::to_string) {
                        self.need_sheet(&related).await?;
                        let primary = self.sheets[&related].primary();
                        if let Some(primary) = primary.map(|field| field.id.clone()) {
                            waiting.push((related, primary));
                        }
                    }
                }
                FIELD_TYPE_ROLLUP => {
                    let relation_id = text_in(&field.option, "relation_field_id").to_string();
                    let target = text_in(&field.option, "target_field_id").to_string();
                    let related = sheet.field(&relation_id).and_then(related_database);
                    if let Some(related) = related.map(str::to_string) {
                        waiting.push((db.clone(), relation_id));
                        waiting.push((related, target));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    async fn load_rows(&mut self, db: &str, ids: Vec<String>) -> Result<()> {
        let (ctx, ws) = (self.ctx, self.ws);
        let found: Vec<HashMap<String, Value>> = stream::iter(
            ids.chunks(ROWS_PER_REQUEST)
                .map(<[String]>::to_vec)
                .collect::<Vec<_>>(),
        )
        .map(|some| async move { fetch_rows(ctx, ws, &some).await })
        .buffer_unordered(REQUESTS_AT_ONCE)
        .try_collect()
        .await?;
        if let Some(sheet) = self.sheets.get_mut(db) {
            for id in ids {
                sheet.rows.insert(id, Value::Null);
            }
            sheet.rows.extend(found.into_iter().flatten());
        }
        Ok(())
    }

    async fn load_related_rows(&mut self) -> Result<()> {
        loop {
            let mut missing: HashMap<String, Vec<String>> = HashMap::new();
            for (db, field_id) in &self.needed {
                let Some(sheet) = self.sheets.get(db) else {
                    continue;
                };
                let Some(related) = sheet.field(field_id).and_then(related_database) else {
                    continue;
                };
                let Some(other) = self.sheets.get(related) else {
                    continue;
                };
                let wanted = missing.entry(related.to_string()).or_default();
                for row in sheet.rows.values() {
                    for id in crate::links::linked_rows(row, field_id) {
                        if !other.rows.contains_key(&id) && !wanted.contains(&id) {
                            wanted.push(id);
                        }
                    }
                }
            }
            missing.retain(|_, ids| !ids.is_empty());
            if missing.is_empty() {
                return Ok(());
            }
            for (db, ids) in missing {
                self.load_rows(&db, ids).await?;
            }
        }
    }
}

async fn fetch_rows(ctx: &Ctx, ws: &str, ids: &[String]) -> Result<HashMap<String, Value>> {
    let wanted: Vec<Value> = ids
        .iter()
        .map(|id| json!({"object_id": id, "collab_type": COLLAB_TYPE_DATABASE_ROW}))
        .collect();
    let answer = ctx
        .client
        .read_by_post(&format!("/api/workspace/{ws}/collab_list"), json!(wanted))
        .await?;
    let Value::Object(found) = answer else {
        return Err(Error::Other(
            "The server did not answer with a list of rows.".into(),
        ));
    };
    let mut rows = on_decode_thread(|| {
        let mut rows = HashMap::new();
        for (id, entry) in &found {
            let Some(encoded) = entry.get("Success") else {
                continue;
            };
            let state = state_in_encoded_collab(encoded.get("encode_collab_v1"))
                .ok_or_else(|| Error::Other(format!("Row {id} cannot be read.")))?;
            let doc = doc_from_state(&state, &format!(" for row {id}"))?;
            rows.insert(id.clone(), row_json(&doc, id)?);
        }
        Ok(rows)
    })?;
    for id in found.iter().filter_map(asked_to_retry_later) {
        let doc = fetch_collab_doc(&ctx.client, ws, id, COLLAB_TYPE_DATABASE_ROW).await?;
        rows.insert(id.clone(), row_json(&doc, id)?);
    }
    Ok(rows)
}

fn asked_to_retry_later<'a>((id, entry): (&'a String, &Value)) -> Option<&'a String> {
    let refusal = entry.pointer("/Failed/error")?.as_str()?;
    appf_core::error::asks_to_retry_later(refusal).then_some(id)
}

fn state_in_encoded_collab(bytes: Option<&Value>) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = bytes?
        .as_array()?
        .iter()
        .map(|byte| u8::try_from(byte.as_u64()?).ok())
        .collect::<Option<_>>()?;
    let (_, rest) = part_with_length(&bytes)?;
    let (state, _) = part_with_length(rest)?;
    Some(state.to_vec())
}

fn part_with_length(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (length, rest) = bytes.split_first_chunk::<8>()?;
    let length = usize::try_from(u64::from_le_bytes(*length)).ok()?;
    rest.split_at_checked(length)
}

async fn members(ctx: &Ctx, ws: &str) -> Result<Vec<Member>> {
    let answer = ctx
        .get(&format!("/api/workspace/{ws}/mentionable-person"), &[])
        .await?;
    let text = |person: &Value, key: &str| match person.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    };
    Ok(answer
        .get("persons")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|person| Member {
            id: text(person, "person_id"),
            uid: text(person, "uid"),
            name: text(person, "name"),
        })
        .collect())
}

impl Book {
    pub async fn load(
        ctx: &Ctx,
        ws: &str,
        open: OpenDatabase<'_>,
        row_ids: &[String],
        field_ids: &[String],
    ) -> Result<Book> {
        let db = open.id.clone();
        let mut loader = Loader {
            ctx,
            ws,
            sheets: HashMap::new(),
            needed: HashSet::new(),
        };
        loader.add(open);
        loader.need(&db, field_ids).await?;
        let wants_people = loader.needed.iter().any(|(db, id)| {
            let field = loader.sheets.get(db).and_then(|sheet| sheet.field(id));
            field.is_some_and(|field| needs_people(field.field_type))
        });
        let (rows, people, profile) = tokio::join!(
            async {
                loader.load_rows(&db, row_ids.to_vec()).await?;
                loader.load_related_rows().await
            },
            async {
                if wants_people {
                    members(ctx, ws).await
                } else {
                    Ok(Vec::new())
                }
            },
            ctx.get("/api/user/profile", &[]),
        );
        rows?;
        let profile = profile?;
        let wishes = profile.get("metadata").unwrap_or(&Value::Null);
        Ok(Book {
            clock: Clock::here(),
            sheets: loader.sheets,
            members: people?,
            day: number_in(wishes, "date_format")
                .and_then(DateStyle::from_id)
                .unwrap_or_default(),
            time: number_in(wishes, "time_format")
                .and_then(TimeStyle::from_id)
                .unwrap_or_default(),
        })
    }

    pub fn sheet(&self, db: &str) -> Option<&Sheet> {
        self.sheets.get(db)
    }

    pub fn has_row(&self, db: &str, row: &str) -> bool {
        self.row(db, row).is_some()
    }

    fn row(&self, db: &str, row: &str) -> Option<&Value> {
        self.sheets
            .get(db)?
            .rows
            .get(row)
            .filter(|row| !row.is_null())
    }

    pub fn held_in(&self, db: &str, row: &str, field: &DatabaseField) -> Option<Held> {
        Some(self.held(field, self.row(db, row)?))
    }

    pub fn is_converted(&self, db: &str, row: &str, field: &DatabaseField) -> bool {
        self.row(db, row)
            .is_some_and(|row| is_of_another_type(field, row))
    }

    pub fn entry_of_row(&self, db: &str, row: &str, key: &str) -> Option<String> {
        match self.row(db, row)?.get(key)? {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(plain_number(number.as_f64()?)),
            _ => None,
        }
    }

    fn text_of_date(&self, date: &DateValue, option: &Value) -> String {
        self.text_of_date_or(date, option, self.day, self.time)
    }

    fn text_of_date_or(
        &self,
        date: &DateValue,
        option: &Value,
        day: DateStyle,
        time: TimeStyle,
    ) -> String {
        let field_day = first_number_in(option, FIELD_DATE_STYLE_KEYS).and_then(DateStyle::from_id);
        let field_time =
            first_number_in(option, FIELD_TIME_STYLE_KEYS).and_then(TimeStyle::from_id);
        self.clock
            .styled(date, field_day.unwrap_or(day), field_time.unwrap_or(time))
    }

    fn held(&self, field: &DatabaseField, row: &Value) -> Held {
        CellReader {
            clock: &self.clock,
            text_of_date: &|date, option| self.text_of_date(date, option),
        }
        .read(field, row)
    }

    fn person(&self, id: &str, field: &DatabaseField) -> String {
        if id == ANONYMOUS {
            return "Anonymous".into();
        }
        let member = self.members.iter().find(|member| member.id == id);
        if let Some(member) = member.filter(|member| !member.name.is_empty()) {
            return member.name.clone();
        }
        let recorded: Value = match field.option.get("persons") {
            Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_default(),
            Some(list) => list.clone(),
            None => Value::Null,
        };
        recorded
            .as_array()
            .into_iter()
            .flatten()
            .find(|person| text_in(person, "id") == id)
            .map(|person| text_in(person, "name").to_string())
            .unwrap_or_default()
    }

    fn user(&self, uid: &str) -> String {
        self.members
            .iter()
            .find(|member| member.uid == uid && !member.name.is_empty())
            .map_or_else(|| format!("User {uid}"), |member| member.name.clone())
    }

    fn title(&self, db: &str, row: &str, path: &RefCell<Vec<Place>>) -> Option<String> {
        let sheet = self.sheets.get(db)?;
        let primary = sheet.primary()?;
        self.row(db, row).filter(|_| sheet.still_has(row))?;
        Some(self.answer_below(db, row, primary, path).text)
    }

    pub fn answer(&self, db: &str, row: &str, field_id: &str) -> Answer {
        match self.sheets.get(db).and_then(|sheet| sheet.field(field_id)) {
            Some(field) => self.answer_below(db, row, field, &RefCell::default()),
            None => Answer::nothing(),
        }
    }

    fn answer_below(
        &self,
        db: &str,
        row_id: &str,
        field: &DatabaseField,
        path: &RefCell<Vec<Place>>,
    ) -> Answer {
        let Some(row) = self.row(db, row_id) else {
            return Answer::nothing();
        };
        if matches!(field.field_type, FIELD_TYPE_FORMULA | FIELD_TYPE_ROLLUP) {
            let place = (db.to_string(), row_id.to_string(), field.id.clone());
            if path.borrow().contains(&place) {
                return Answer::fault(format!("the field {:?} uses its own value", field.name));
            }
            path.borrow_mut().push(place);
            let answer = if field.field_type == FIELD_TYPE_FORMULA {
                self.formula_answer(db, row_id, field, path)
            } else {
                self.rollup_answer(db, row, field, path)
            };
            path.borrow_mut().pop();
            return answer;
        }
        let between = ", ";
        match self.held(field, row) {
            Held::Blank if field.field_type == FIELD_TYPE_CHECKBOX => {
                Answer::new("No", Meaning::Check(false))
            }
            Held::Blank => Answer::nothing(),
            Held::Text(text) => Answer::new(text, Meaning::Text),
            Held::Number(text) => {
                let meaning = text
                    .parse()
                    .ok()
                    .filter(|number: &f64| number.is_finite())
                    .map_or(Meaning::Text, Meaning::Number);
                Answer::new(number_format(&field.option).write_text(&text), meaning)
            }
            Held::Check(flag) => Answer::new(if flag { "Yes" } else { "No" }, Meaning::Check(flag)),
            Held::Date(date) => Answer::new(
                self.text_of_date(&as_its_field_shows_it(field, date), &field.option),
                Meaning::Date(date),
            ),
            Held::Options(ids) => {
                let options: Vec<SelectOption> = select_options(&field.option);
                Answer::new(
                    names_of(&options, &ids).join(between),
                    Meaning::Options(ids),
                )
            }
            Held::Tasks(tasks) => {
                let done = tasks.iter().filter(|(_, done)| *done).count();
                let share = if tasks.is_empty() {
                    0.0
                } else {
                    done as f64 / tasks.len() as f64
                };
                Answer::new(text_of_tasks(&tasks, between), Meaning::Tasks(share))
            }
            Held::People(ids) => {
                let names: Vec<String> = ids.iter().map(|id| self.person(id, field)).collect();
                Answer::new(names.join(between), Meaning::People(ids))
            }
            Held::User(uid) => Answer::new(self.user(&uid), Meaning::People(vec![uid])),
            Held::Rows(ids) => {
                let related = related_database(field).unwrap_or_default();
                let titles: Vec<String> = ids
                    .iter()
                    .filter_map(|id| self.title(related, id, path))
                    .collect();
                Answer::new(titles.join(between), Meaning::Rows(ids))
            }
            Held::Files(names) => Answer::new(names.join(between), Meaning::Files(names.len())),
            Held::Length(milliseconds) => Answer::new(
                length_of_time(milliseconds),
                Meaning::Number(milliseconds as f64),
            ),
        }
    }

    fn formula_answer(
        &self,
        db: &str,
        row_id: &str,
        field: &DatabaseField,
        path: &RefCell<Vec<Place>>,
    ) -> Answer {
        let Some(sheet) = self.sheets.get(db) else {
            return Answer::nothing();
        };
        let formula = match sheet.table.formula(&field.id) {
            Some(Ok(formula)) => formula,
            Some(Err(fault)) => return Answer::fault(fault.to_string()),
            None => return Answer::nothing(),
        };
        let cell = |column: &Column| self.cell_for_formula(db, row_id, column, path);
        match sheet.table.calculate(formula, row_id, &self.clock, &cell) {
            Ok(value) => self.answer_of_value(&value, field),
            Err(fault) => Answer::fault(fault.to_string()),
        }
    }

    fn answer_of_value(&self, value: &FormulaValue, field: &DatabaseField) -> Answer {
        match value {
            FormulaValue::Nothing => Answer::nothing(),
            FormulaValue::Text(text) => Answer::new(text.clone(), Meaning::Text),
            FormulaValue::Number(number) => Answer::new(
                number_format(&field.option).write(*number),
                Meaning::Number(*number),
            ),
            FormulaValue::Boolean(flag) => {
                Answer::new(if *flag { "Yes" } else { "No" }, Meaning::Check(*flag))
            }
            FormulaValue::Date(date) => Answer::new(
                self.clock.styled(date, self.day, self.time),
                Meaning::Date(DateValue {
                    end: Some(date.end.unwrap_or(date.start)),
                    ..*date
                }),
            ),
            FormulaValue::List(items) => {
                let items: Vec<Answer> = items
                    .iter()
                    .map(|item| self.answer_of_value(item, field))
                    .collect();
                let texts: Vec<&str> = items.iter().map(|item| item.text.as_str()).collect();
                Answer::new(texts.join(", "), Meaning::Text)
            }
        }
    }

    fn cell_for_formula(
        &self,
        db: &str,
        row_id: &str,
        column: &Column,
        path: &RefCell<Vec<Place>>,
    ) -> FormulaValue {
        let Some(field) = self.sheets.get(db).and_then(|s| s.field(&column.id)) else {
            return FormulaValue::Nothing;
        };
        let Some(row) = self.row(db, row_id) else {
            return FormulaValue::Nothing;
        };
        let gives_text = column.content == Content::Plain(appf_formula::Kind::Text);
        let gives_a_list = matches!(column.content, Content::Plain(appf_formula::Kind::List(_)));
        let texts = |names: Vec<String>| {
            FormulaValue::List(names.into_iter().map(FormulaValue::Text).collect())
        };
        if field.field_type == FIELD_TYPE_ROLLUP {
            let answer = self.answer_below(db, row_id, field, path);
            return match answer.meaning {
                Meaning::List(items) => texts(
                    items
                        .into_iter()
                        .map(|item| item.text)
                        .filter(|text| !text.is_empty())
                        .collect(),
                ),
                _ if gives_a_list => texts(Vec::new()),
                Meaning::Number(number) if !gives_text => FormulaValue::number(number),
                _ if gives_text && !answer.text.is_empty() => FormulaValue::Text(answer.text),
                _ => FormulaValue::Nothing,
            };
        }
        match self.held(field, row) {
            Held::Blank if field.field_type == FIELD_TYPE_CHECKBOX => FormulaValue::Boolean(false),
            Held::Blank if gives_text => FormulaValue::text(""),
            Held::Blank if gives_a_list => texts(Vec::new()),
            Held::Blank => FormulaValue::Nothing,
            Held::Text(text) => FormulaValue::Text(text),
            Held::Number(text) => text
                .parse()
                .map_or(FormulaValue::Nothing, FormulaValue::number),
            Held::Check(flag) => FormulaValue::Boolean(flag),
            Held::Date(date) => FormulaValue::Date(date),
            Held::Options(ids) => {
                let names = names_of(&select_options(&field.option), &ids);
                if gives_text {
                    FormulaValue::Text(names.into_iter().next().unwrap_or_default())
                } else {
                    texts(names)
                }
            }
            Held::Tasks(tasks) => {
                let done = tasks.iter().filter(|(_, done)| *done).count();
                let share = if tasks.is_empty() {
                    0.0
                } else {
                    done as f64 / tasks.len() as f64
                };
                FormulaValue::Number((share * 100.0).round())
            }
            Held::People(ids) => texts(ids.iter().map(|id| self.person(id, field)).collect()),
            Held::User(uid) => texts(vec![self.user(&uid)]),
            Held::Rows(ids) => {
                let related = related_database(field).unwrap_or_default();
                texts(
                    ids.iter()
                        .filter_map(|id| self.title(related, id, path))
                        .collect(),
                )
            }
            Held::Files(names) => texts(names),
            Held::Length(milliseconds) => FormulaValue::Number(milliseconds as f64),
        }
    }

    fn rollup_answer(
        &self,
        db: &str,
        row: &Value,
        field: &DatabaseField,
        path: &RefCell<Vec<Place>>,
    ) -> Answer {
        let relation_id = text_in(&field.option, "relation_field_id");
        let relation = self.sheets.get(db).and_then(|s| s.field(relation_id));
        let Some((relation, related)) =
            relation.and_then(|field| Some((field, related_database(field)?)))
        else {
            return Answer::nothing();
        };
        let ids = match self.held(relation, row) {
            Held::Rows(ids) => ids,
            _ => Vec::new(),
        };
        let target = self
            .sheets
            .get(related)
            .and_then(|sheet| sheet.field(text_in(&field.option, "target_field_id")));
        let answers: Vec<Answer> = match target {
            Some(target) => ids
                .iter()
                .filter(|id| self.has_row(related, id))
                .map(|id| self.target_answer(related, id, target, path))
                .collect(),
            None => Vec::new(),
        };
        if let Some(fault) = answers.iter().find_map(|answer| answer.fault.as_ref()) {
            return Answer::fault(fault.clone());
        }
        self.rolled(field, target, ids.len(), &answers)
    }

    fn target_answer(
        &self,
        db: &str,
        row: &str,
        target: &DatabaseField,
        path: &RefCell<Vec<Place>>,
    ) -> Answer {
        let untouched = self
            .row(db, row)
            .is_some_and(|row| self.held(target, row) == Held::Blank);
        let answer = self.answer_below(db, row, target, path);
        if untouched && target.field_type == FIELD_TYPE_CHECKBOX {
            return Answer::nothing();
        }
        answer
    }

    fn rolled(
        &self,
        field: &DatabaseField,
        target: Option<&DatabaseField>,
        linked: usize,
        answers: &[Answer],
    ) -> Answer {
        let option = target.map_or(&Value::Null, |target| &target.option);
        roll_up(
            &Calculation::of(&field.option),
            target,
            linked,
            answers,
            &|date| self.text_of_date_or(date, option, DateStyle::default(), TimeStyle::default()),
        )
    }
}

fn as_its_field_shows_it(field: &DatabaseField, date: DateValue) -> DateValue {
    match field.field_type {
        FIELD_TYPE_CREATED_TIME | FIELD_TYPE_LAST_EDITED_TIME => DateValue {
            with_time: field.option.get("include_time") == Some(&Value::Bool(true)),
            ..date
        },
        _ => date,
    }
}

fn length_of_time(milliseconds: i64) -> String {
    let sign = if milliseconds < 0 { "-" } else { "" };
    let seconds = milliseconds.unsigned_abs() / 1000;
    let parts: Vec<String> = [
        (seconds / 3600, "h"),
        (seconds / 60 % 60, "m"),
        (seconds % 60, "s"),
    ]
    .into_iter()
    .filter(|(amount, _)| *amount > 0)
    .map(|(amount, unit)| format!("{amount}{unit}"))
    .collect();
    if parts.is_empty() {
        "0m".into()
    } else {
        format!("{sign}{}", parts.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use appf_formula::Moment;

    fn field(id: &str, field_type: i64, option: Value) -> DatabaseField {
        DatabaseField {
            id: id.into(),
            name: id.into(),
            field_type,
            primary: id == "name",
            option,
            options_by_type: Value::Null,
        }
    }

    fn sheet(fields: Vec<DatabaseField>, rows: &[(&str, Value)]) -> Sheet {
        Sheet {
            table: table_of(&fields),
            live_rows: None,
            fields,
            rows: rows
                .iter()
                .map(|(id, row)| (id.to_string(), row.clone()))
                .collect(),
        }
    }

    fn book_of(sheets: HashMap<String, Sheet>) -> Book {
        Book {
            clock: Clock::at(Moment::from_seconds(0), "UTC").expect("a zone"),
            sheets,
            members: Vec::new(),
            day: DateStyle::default(),
            time: TimeStyle::default(),
        }
    }

    fn date_in(option: Value) -> String {
        let date = DateValue::single(Moment::from_seconds(1_787_493_600), true);
        book_of(HashMap::new()).text_of_date(&date, &option)
    }

    #[test]
    fn a_date_field_made_in_the_web_app_reads_in_its_own_friendly_style() {
        let option = json!({"date_format_v2": 3, "time_format_v2": 1, "include_time": true});
        assert_eq!(date_in(option), "Aug 23, 2026 14:00");
    }

    #[test]
    fn a_field_with_only_the_old_date_key_still_reads_in_that_style() {
        let option = json!({"date_format": 3, "time_format": 1});
        assert_eq!(date_in(option), "Aug 23, 2026 14:00");
    }

    #[test]
    fn the_web_app_key_wins_over_the_old_key_of_the_same_field() {
        let option =
            json!({"date_format_v2": 2, "date_format": 3, "time_format_v2": 1, "time_format": 0});
        assert_eq!(date_in(option), "2026-08-23 14:00");
    }

    #[test]
    fn a_created_or_edited_time_shows_its_time_only_when_its_field_includes_the_time() {
        let made = field(
            "made",
            FIELD_TYPE_CREATED_TIME,
            json!({"include_time": true, "date_format_v2": 3, "time_format_v2": 1}),
        );
        let edited = field(
            "edited",
            FIELD_TYPE_LAST_EDITED_TIME,
            json!({"date_format_v2": 3}),
        );
        let row = json!({"id": "r", "created_at": 1_787_493_600, "last_modified": 1_787_493_600});
        let book = book_of(HashMap::from([(
            "db".into(),
            sheet(vec![made, edited], &[("r", row)]),
        )]));
        assert_eq!(book.answer("db", "r", "made").text, "Aug 23, 2026 14:00");
        assert_eq!(book.answer("db", "r", "edited").text, "Aug 23, 2026");
        assert_eq!(
            book.answer("db", "r", "edited").meaning,
            Meaning::Date(DateValue::single(Moment::from_seconds(1_787_493_600), true))
        );
    }

    #[test]
    fn a_date_range_shows_both_ends_in_the_style_of_its_field() {
        let due = field(
            "due",
            FIELD_TYPE_DATE_TIME,
            json!({"date_format_v2": 3, "time_format_v2": 0}),
        );
        let cell = json!({"field_type": FIELD_TYPE_DATE_TIME, "data": "1787493600",
            "end_timestamp": "1787580000", "is_range": true, "include_time": true});
        let row = json!({"id": "r", "cells": {"due": cell}});
        let book = book_of(HashMap::from([(
            "db".into(),
            sheet(vec![due], &[("r", row)]),
        )]));
        assert_eq!(
            book.answer("db", "r", "due").text,
            "Aug 23, 2026 2:00 PM → Aug 24, 2026 2:00 PM"
        );
    }

    #[test]
    fn a_rollup_date_of_a_target_with_no_format_reads_as_the_web_app_default_not_the_account_style()
    {
        let mut book = book_of(HashMap::new());
        book.day = DateStyle::Iso;
        book.time = TimeStyle::TwentyFourHours;
        let date = DateValue::single(Moment::from_seconds(1_787_493_600), true);
        let rolled = book.text_of_date_or(
            &date,
            &Value::Null,
            DateStyle::default(),
            TimeStyle::default(),
        );
        assert_eq!(rolled, "08/23/2026 2:00 PM");
        assert_eq!(book.text_of_date(&date, &Value::Null), "2026-08-23 14:00");
    }

    fn projects_linked_to_tasks(live: &[&str]) -> Book {
        let linked = json!({"field_type": FIELD_TYPE_RELATION, "data": ["t1", "t2", "t3"]});
        let projects = sheet(
            vec![
                field("name", FIELD_TYPE_RICH_TEXT, Value::Null),
                field(
                    "tasks",
                    FIELD_TYPE_RELATION,
                    json!({"database_id": "tasks-db"}),
                ),
                field(
                    "via",
                    FIELD_TYPE_FORMULA,
                    json!({"expression": "prop(\"tasks\")"}),
                ),
                rollup("count", "name", 5, ""),
                rollup("listed", "name", 10, ""),
            ],
            &[("p1", json!({"id": "p1", "cells": {"tasks": linked}}))],
        );
        let task = |id: &str| {
            let name = json!({"field_type": FIELD_TYPE_RICH_TEXT, "data": id});
            (id.to_string(), json!({"id": id, "cells": {"name": name}}))
        };
        let mut tasks = sheet(vec![field("name", FIELD_TYPE_RICH_TEXT, Value::Null)], &[]);
        tasks.rows = ["t1", "t2", "t3"].into_iter().map(task).collect();
        tasks.live_rows = Some(live.iter().map(|id| id.to_string()).collect());
        book_of(HashMap::from([
            ("projects".into(), projects),
            ("tasks-db".into(), tasks),
        ]))
    }

    #[test]
    fn a_relation_cell_and_a_formula_over_it_leave_out_a_row_deleted_from_its_database() {
        let book = projects_linked_to_tasks(&["t1", "t3"]);
        assert_eq!(book.answer("projects", "p1", "tasks").text, "t1, t3");
        assert_eq!(book.answer("projects", "p1", "via").text, "t1, t3");
        let none_left = projects_linked_to_tasks(&[]);
        assert_eq!(none_left.answer("projects", "p1", "tasks").text, "");
        assert_eq!(none_left.answer("projects", "p1", "via").text, "");
    }

    #[test]
    fn a_relation_filter_still_counts_a_deleted_linked_row_as_the_web_app_does() {
        let none_left = projects_linked_to_tasks(&[]);
        let fits = |number: i64, content: &str| {
            let condition = crate::filter::Condition {
                field_id: "tasks".into(),
                family: crate::filter::Family::Relation,
                number,
                content: content.into(),
                hangs_on_today: false,
            };
            let test = condition.test(&none_left.clock).expect("a test");
            test.fits(&none_left.clock, &|field| {
                none_left.answer("projects", "p1", field)
            })
        };
        assert_eq!(none_left.answer("projects", "p1", "tasks").text, "");
        assert!(!fits(0, ""));
        assert!(fits(1, ""));
        assert!(fits(2, "[\"t2\"]"));
        assert!(!fits(3, "[\"t2\"]"));
    }

    #[test]
    fn a_rollup_still_counts_a_deleted_linked_row_as_the_web_app_does() {
        let book = projects_linked_to_tasks(&["t1", "t3"]);
        assert_eq!(book.answer("projects", "p1", "count").text, "3");
    }

    #[test]
    fn a_related_database_whose_views_were_not_read_shows_every_linked_row() {
        let mut book = projects_linked_to_tasks(&[]);
        book.sheets.get_mut("tasks-db").expect("tasks").live_rows = None;
        assert_eq!(book.answer("projects", "p1", "tasks").text, "t1, t2, t3");
    }

    fn rollup(id: &str, target: &str, calculation: i64, condition: &str) -> DatabaseField {
        let option = json!({"relation_field_id": "tasks", "target_field_id": target,
            "calculation_type": calculation, "condition_value": condition});
        field(id, FIELD_TYPE_ROLLUP, option)
    }

    fn rolled_over_no_links(rollup: DatabaseField) -> String {
        let id = rollup.id.clone();
        let projects = sheet(
            vec![
                field("name", FIELD_TYPE_RICH_TEXT, Value::Null),
                field(
                    "tasks",
                    FIELD_TYPE_RELATION,
                    json!({"database_id": "tasks-db"}),
                ),
                rollup,
            ],
            &[("idle", json!({"id": "idle", "cells": {}}))],
        );
        let state =
            json!({"content": json!({"options": [{"id": "done", "name": "Done"}]}).to_string()});
        let tasks = sheet(
            vec![
                field("name", FIELD_TYPE_RICH_TEXT, Value::Null),
                field("finished", FIELD_TYPE_CHECKBOX, Value::Null),
                field("state", FIELD_TYPE_SINGLE_SELECT, state),
            ],
            &[],
        );
        let book = book_of(HashMap::from([
            ("projects".into(), projects),
            ("tasks-db".into(), tasks),
        ]));
        let answer = book.answer("projects", "idle", &id);
        assert_eq!(answer.fault, None);
        answer.text
    }

    #[test]
    fn a_count_checked_rollup_of_a_row_with_no_links_reads_zero() {
        assert_eq!(rolled_over_no_links(rollup("r", "finished", 13, "")), "0");
        assert_eq!(rolled_over_no_links(rollup("r", "finished", 14, "")), "0");
    }

    #[test]
    fn a_count_value_rollup_of_a_row_with_no_links_reads_zero_when_it_has_options() {
        let counted = rollup("r", "state", 18, "[\"done\"]");
        assert_eq!(rolled_over_no_links(counted), "0");
        assert_eq!(rolled_over_no_links(rollup("r", "state", 18, "")), "");
    }

    #[test]
    fn the_counts_of_a_row_with_no_links_read_zero_as_in_the_web_app() {
        for calculation in [5, 6, 7, 17] {
            let counted = rollup("r", "name", calculation, "");
            assert_eq!(rolled_over_no_links(counted), "0", "{calculation}");
        }
    }

    #[test]
    fn a_percent_rollup_of_a_row_with_no_links_stays_empty() {
        for (target, calculation) in [
            ("finished", 19),
            ("finished", 20),
            ("name", 15),
            ("name", 16),
        ] {
            let shown = rolled_over_no_links(rollup("r", target, calculation, ""));
            assert_eq!(shown, "", "{calculation}");
        }
        assert_eq!(rolled_over_no_links(rollup("r", "name", 4, "")), "");
        assert_eq!(rolled_over_no_links(rollup("r", "gone", 13, "")), "");
    }

    #[test]
    fn a_length_of_time_is_short() {
        for (milliseconds, shown) in [
            (5_400_000, "1h 30m"),
            (0, "0m"),
            (61_000, "1m 1s"),
            (-3_600_000, "-1h"),
        ] {
            assert_eq!(length_of_time(milliseconds), shown);
        }
    }

    #[test]
    fn the_state_is_found_in_an_encoded_collab() {
        let mut bytes = Vec::new();
        for part in [&[9u8, 9][..], &[1, 2, 3]] {
            bytes.extend((part.len() as u64).to_le_bytes());
            bytes.extend(part);
        }
        bytes.extend([0, 0, 0, 0]);
        let found = |bytes: &[u8]| state_in_encoded_collab(Some(&json!(bytes)));
        assert_eq!(found(&bytes), Some(vec![1, 2, 3]));
        assert_eq!(found(&bytes[..12]), None);
        assert_eq!(found(&[255; 8]), None);
    }
}
