use std::collections::HashSet;

use appf_core::collab_edit::*;
use appf_core::collab_fields::DatabaseField;
use appf_core::output::{print_json, print_table, str_field, term_safe, term_safe_line};
use appf_core::reminders::local_zone;
use appf_core::{Ctx, Error, Result};
use appf_doc::ops::ROW_PREFIX;
use appf_formula::{Clock, Moment, NumberFormat};
use serde_json::{json, Map, Value};

use crate::book::{Answer, Book, Meaning};
use crate::cell_keys::CellKeys;
use crate::cells::{display_cell, short};
use crate::cmds::{all_row_ids, details, fetch_fields, items, resolve_database};
use crate::columns::fields_in_view_order;
use crate::date_reminders::{shown_reminder, YourReminders};
use crate::filter::{condition_in, stored_rules, Rule};
use crate::held::number_format;
use crate::open::OpenDatabase;
use crate::order::{in_order, key_of, sort_in, stored_sorts, Sort};
use crate::row_actions::{look_json, look_lines, read_look};
use crate::RowsArgs;

pub const CELL_WIDTH: usize = 40;

fn is_worked_out(field_type: i64) -> bool {
    matches!(field_type, FIELD_TYPE_FORMULA | FIELD_TYPE_ROLLUP)
}

fn shows_names(field_type: i64) -> bool {
    matches!(
        field_type,
        FIELD_TYPE_RELATION
            | FIELD_TYPE_PERSON
            | FIELD_TYPE_MEDIA
            | FIELD_TYPE_TIME
            | FIELD_TYPE_CREATED_BY
            | FIELD_TYPE_LAST_EDITED_BY
    )
}

fn is_dated(field_type: i64) -> bool {
    matches!(
        field_type,
        FIELD_TYPE_DATE_TIME | FIELD_TYPE_CREATED_TIME | FIELD_TYPE_LAST_EDITED_TIME
    )
}

fn is_searched(field_type: i64) -> bool {
    !matches!(
        field_type,
        FIELD_TYPE_FORMULA
            | FIELD_TYPE_MEDIA
            | FIELD_TYPE_CREATED_TIME
            | FIELD_TYPE_LAST_EDITED_TIME
    )
}

fn type_of(raw_field: &Value) -> i64 {
    raw_field
        .get("field_type_id")
        .and_then(Value::as_i64)
        .unwrap_or(-1)
}

fn is_formatted_number(raw_field: &Value) -> bool {
    type_of(raw_field) == FIELD_TYPE_NUMBER
        && raw_field
            .get("type_option")
            .is_some_and(|option| number_format(option) != NumberFormat::PLAIN)
}

fn fields_to_work_out(raw_fields: &Value, as_json: bool) -> Vec<String> {
    items(raw_fields)
        .iter()
        .filter(|field| {
            is_worked_out(type_of(field))
                || is_formatted_number(field)
                || (!as_json && (shows_names(type_of(field)) || is_dated(type_of(field))))
        })
        .map(|field| str_field(field, "id", "").to_string())
        .collect()
}

struct Shown<'a> {
    book: &'a Book,
    db: &'a str,
    fields: &'a [String],
    keys: &'a CellKeys,
    as_json: bool,
}

impl Shown<'_> {
    fn put_into(&self, row: &mut Value) {
        let row_id = str_field(row, "id", "").to_string();
        let Some(sheet) = self.book.sheet(self.db) else {
            return;
        };
        let mut faults = serde_json::Map::new();
        let row_was_read = self.book.has_row(self.db, &row_id);
        for field in self.fields.iter().filter_map(|id| sheet.field(id)) {
            if is_dated(field.field_type) && !row_was_read {
                continue;
            }
            let answer = self.book.answer(self.db, &row_id, &field.id);
            let text = match answer.fault {
                Some(fault) if self.as_json => {
                    faults.insert(self.keys.of(&field.id, &field.name), json!(fault));
                    continue;
                }
                Some(fault) => format!("error: {fault}"),
                None => answer.text,
            };
            if let Some(cells) = row.get_mut("cells").and_then(Value::as_object_mut) {
                let key = self.keys.of(&field.id, &field.name);
                if self.as_json {
                    cells.insert(key, json!(text));
                } else {
                    put_text(cells, &key, text);
                }
            }
        }
        for field in &sheet.fields {
            if self.book.is_converted(self.db, &row_id, field) {
                let answer = self.book.answer(self.db, &row_id, &field.id);
                let cell = json_of(field, &answer);
                if let Some(cells) = row.get_mut("cells").and_then(Value::as_object_mut) {
                    let key = self.keys.of(&field.id, &field.name);
                    cells.insert(key.clone(), cell);
                    if !self.as_json && is_dated(field.field_type) {
                        put_text(cells, &key, answer.text);
                    }
                }
            }
        }
        if !faults.is_empty() {
            if let Some(row) = row.as_object_mut() {
                row.insert("cell_errors".into(), Value::Object(faults));
            }
        }
    }
}

fn put_text(cells: &mut serde_json::Map<String, Value>, key: &str, text: String) {
    match cells.get_mut(key).and_then(Value::as_object_mut) {
        Some(date) if date.contains_key("start") => {
            date.insert("shown".into(), json!(text));
        }
        _ => {
            cells.insert(key.to_string(), json!(text));
        }
    }
}

fn json_of(field: &DatabaseField, answer: &Answer) -> Value {
    match &answer.meaning {
        Meaning::Nothing if field.field_type != FIELD_TYPE_MULTI_SELECT => Value::Null,
        Meaning::Check(flag) => json!(flag),
        Meaning::Number(number) if field.field_type == FIELD_TYPE_TIME => json!(*number as i64),
        Meaning::Date(date) => {
            let clock = Clock::here();
            let day = |at: Moment| clock.write(at, "YYYY-MM-DD");
            let time = |at: Moment| clock.write(at, "YYYY-MM-DD HH:mm:ss");
            json!({
                "start": at_utc(date.start),
                "end": date.end.map(at_utc),
                "include_time": date.with_time,
                "is_range": date.end.is_some(),
                "pretty_start_date": day(date.start),
                "pretty_start_datetime": time(date.start),
                "pretty_end_date": date.end.map(day),
                "pretty_end_datetime": date.end.map(time),
            })
        }
        _ if field.field_type == FIELD_TYPE_MULTI_SELECT => {
            let names = answer.text.split(", ").filter(|name| !name.is_empty());
            Value::Array(names.map(|name| json!(name)).collect())
        }
        _ => json!(answer.text),
    }
}

fn at_utc(moment: Moment) -> String {
    Clock::at(moment, "UTC").map_or_else(String::new, |clock| {
        clock.write(moment, "YYYY-MM-DD[T]HH:mm:ss[+00:00]")
    })
}

#[derive(Default)]
struct Query {
    rules: Vec<Rule>,
    sorts: Vec<Sort>,
    search: Option<(String, Vec<String>)>,
    columns: Option<Vec<String>>,
    row_ids: Option<Vec<String>>,
}

fn columns_of(fields: &[DatabaseField], order: &[String], hidden: &[String]) -> Vec<String> {
    let is_primary = |id: &str| fields.iter().any(|field| field.primary && field.id == id);
    let mut ids: Vec<String> = Vec::new();
    for id in order {
        let is_known = fields.iter().any(|field| &field.id == id);
        if is_known && (is_primary(id) || !hidden.contains(id)) && !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    if let Some(primary) = fields.iter().find(|field| field.primary) {
        if !ids.contains(&primary.id) {
            ids.insert(0, primary.id.clone());
        }
    }
    ids
}

async fn query_in(
    open: &OpenDatabase<'_>,
    fields: &[DatabaseField],
    clock: &Clock,
    args: &RowsArgs,
) -> Result<Query> {
    let mut query = Query::default();
    if args.as_view {
        let view = open.view_named(&args.db).await?;
        query.rules = stored_rules(fields, &view.filters)?;
        query.sorts = stored_sorts(fields, &view.sorts);
        query.columns = Some(columns_of(fields, &view.field_ids, &view.hidden_fields));
        query.row_ids = Some(view.row_ids.clone());
    }
    let mut given = Vec::new();
    for text in &args.filter {
        let condition = condition_in(open.ctx, open.ws, fields, clock, text).await?;
        given.push(Rule::One(condition));
    }
    query.rules.push(if args.any {
        Rule::Any(given)
    } else {
        Rule::All(given)
    });
    if !args.sort.is_empty() {
        query.sorts = args
            .sort
            .iter()
            .map(|text| sort_in(fields, text))
            .collect::<Result<_>>()?;
    }
    let wanted = args.search.as_deref().unwrap_or_default().trim();
    if !wanted.is_empty() {
        let searched = fields
            .iter()
            .filter(|field| is_searched(field.field_type))
            .filter(|field| {
                let columns = query.columns.as_ref();
                columns.is_none_or(|columns| columns.contains(&field.id))
            })
            .map(|field| field.id.clone())
            .collect();
        query.search = Some((wanted.to_lowercase(), searched));
    }
    Ok(query)
}

async fn wanted_ids(ctx: &Ctx, ws: &str, db: &str, args: &RowsArgs) -> Result<Vec<String>> {
    let mut ids: Vec<String> = match &args.updated_after {
        Some(after) => {
            let data = ctx
                .client
                .get_database_row_ids_updated(ws, db, Some(after))
                .await?;
            items(&data)
                .iter()
                .map(|r| str_field(r, "row_id", "").to_string())
                .collect()
        }
        None => all_row_ids(ctx, ws, db).await?,
    };
    ids.retain(|id| !id.is_empty());
    Ok(ids)
}

struct Found {
    ids: Vec<String>,
    book: Option<Book>,
    columns: Option<Vec<String>>,
    order: Vec<String>,
}

async fn find(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    args: &RowsArgs,
    shown: &[String],
    ids: Vec<String>,
) -> Result<Found> {
    let limit = args.limit.unwrap_or(usize::MAX);
    let asks =
        args.as_view || !args.filter.is_empty() || !args.sort.is_empty() || args.search.is_some();
    let mut ids = ids;
    if !asks {
        ids.truncate(limit);
        if ids.is_empty() {
            return Ok(Found {
                ids,
                book: None,
                columns: None,
                order: Vec::new(),
            });
        }
        let open = OpenDatabase::open(ctx, ws, db).await?;
        let order = ids_of(&fields_in_view_order(&open, &args.db).await);
        let book = Book::load(ctx, ws, open, &ids, shown).await?;
        return Ok(Found {
            ids,
            book: Some(book),
            columns: None,
            order,
        });
    }
    let open = OpenDatabase::open(ctx, ws, db).await?;
    let fields = fields_in_view_order(&open, &args.db).await;
    let clock = Clock::here();
    let query = query_in(&open, &fields, &clock, args).await?;
    if let Some(in_view) = query.row_ids {
        let known: HashSet<String> = ids.into_iter().collect();
        ids = in_view;
        ids.retain(|id| known.contains(id));
    }
    let test = Rule::All(query.rules).test(&clock);
    let mut needed = shown.to_vec();
    needed.extend(test.iter().flat_map(|test| test.field_ids()));
    needed.extend(query.sorts.iter().map(|sort| sort.field_id.clone()));
    if let Some((_, searched)) = &query.search {
        needed.extend(searched.iter().cloned());
    }
    let book = Book::load(ctx, ws, open, &ids, &needed).await?;
    ids.retain(|row| {
        let answer = |field: &str| book.answer(db, row, field);
        book.has_row(db, row)
            && test.as_ref().is_none_or(|test| test.fits(&clock, &answer))
            && query.search.as_ref().is_none_or(|(wanted, searched)| {
                searched.iter().any(|field| {
                    searched_text(&answer(field))
                        .to_lowercase()
                        .contains(wanted)
                })
            })
    });
    if !query.sorts.is_empty() {
        ids = in_order(ids, &query.sorts, &|row| {
            let sheet = book.sheet(db);
            query
                .sorts
                .iter()
                .filter_map(|sort| {
                    let field = sheet?.field(&sort.field_id)?;
                    Some(key_of(field, &book.answer(db, row, &field.id)))
                })
                .collect()
        });
    }
    ids.truncate(limit);
    Ok(Found {
        ids,
        book: Some(book),
        columns: query.columns,
        order: ids_of(&fields),
    })
}

pub(crate) async fn rows_of_view(
    ctx: &Ctx,
    ws: &str,
    db: &str,
    view_id: &str,
    field_ids: &[String],
) -> Result<(Vec<String>, Option<Book>)> {
    let args = RowsArgs {
        db: view_id.to_string(),
        limit: None,
        updated_after: None,
        filter: Vec::new(),
        any: false,
        sort: Vec::new(),
        search: None,
        as_view: true,
    };
    let ids = all_row_ids(ctx, ws, db).await?;
    let found = find(ctx, ws, db, &args, field_ids, ids).await?;
    Ok((found.ids, found.book))
}

pub(crate) fn ids_of(fields: &[DatabaseField]) -> Vec<String> {
    fields.iter().map(|field| field.id.clone()).collect()
}

fn searched_text(answer: &Answer) -> &str {
    if matches!(answer.meaning, Meaning::Check(_)) {
        ""
    } else {
        &answer.text
    }
}

fn in_the_order_of(ids: &[String], mut rows: Vec<Value>) -> Vec<Value> {
    rows.sort_by_key(|row| {
        let id = str_field(row, "id", "");
        ids.iter().position(|known| known == id)
    });
    rows
}

pub async fn list(ctx: &Ctx, ws: &str, args: &RowsArgs) -> Result<()> {
    let db = resolve_database(ctx, ws, &args.db).await?;
    let (fields, ids) = tokio::join!(fetch_fields(ctx, ws, &db), wanted_ids(ctx, ws, &db, args));
    let (raw_fields, _) = fields?;
    let shown = fields_to_work_out(&raw_fields, ctx.json);
    let found = find(ctx, ws, &db, args, &shown, ids?).await?;
    let mut rows = details(ctx, ws, &db, &found.ids, false).await?;
    let keys = CellKeys::of_fields(&raw_fields);
    rows.iter_mut().for_each(|row| keys.settle(row));
    if found.columns.is_some() || !args.sort.is_empty() {
        rows = in_the_order_of(&found.ids, rows);
    }
    if let Some(book) = &found.book {
        let shown = Shown {
            book,
            db: &db,
            fields: &shown,
            keys: &keys,
            as_json: ctx.json,
        };
        rows.iter_mut().for_each(|row| shown.put_into(row));
    }
    if ctx.json {
        if let Some(columns) = &found.columns {
            let kept = cell_keys_of(&fields_of(&raw_fields, columns), &keys);
            rows.iter_mut().for_each(|row| keep_cells(row, &kept));
        }
        print_json(&Value::Array(rows));
        return Ok(());
    }
    if rows.is_empty() {
        println!("No rows.");
        return Ok(());
    }
    let columns = found.columns.as_deref().unwrap_or(&found.order);
    print_rows(&raw_fields, &keys, columns, &rows);
    Ok(())
}

fn fields_of<'f>(raw_fields: &'f Value, columns: &[String]) -> Vec<&'f Value> {
    let fields = items(raw_fields);
    columns
        .iter()
        .filter_map(|id| fields.iter().find(|f| str_field(f, "id", "") == id))
        .collect()
}

fn cell_keys_of(fields: &[&Value], keys: &CellKeys) -> Vec<String> {
    fields
        .iter()
        .map(|field| keys.of(str_field(field, "id", ""), str_field(field, "name", "?")))
        .collect()
}

fn keep_cells(row: &mut Value, keys: &[String]) {
    for part in ["cells", "cell_errors"] {
        if let Some(cells) = row.get_mut(part).and_then(Value::as_object_mut) {
            cells.retain(|key, _| keys.contains(key));
        }
    }
    if row.get("cell_errors") == Some(&json!({})) {
        row.as_object_mut().map(|row| row.remove("cell_errors"));
    }
}

fn print_rows(raw_fields: &Value, keys: &CellKeys, columns: &[String], rows: &[Value]) {
    let (headers, table) = rows_table(raw_fields, keys, columns, rows);
    let headers: Vec<&str> = headers.iter().map(String::as_str).collect();
    print_table(&headers, &table);
    println!("{} row(s)", table.len());
}

fn rows_table(
    raw_fields: &Value,
    keys: &CellKeys,
    columns: &[String],
    rows: &[Value],
) -> (Vec<String>, Vec<Vec<String>>) {
    let shown = fields_of(raw_fields, columns);
    let keys = cell_keys_of(&shown, keys);
    let mut headers = vec!["ROW".to_string()];
    headers.extend(keys.iter().cloned());
    let table = rows
        .iter()
        .map(|row| {
            let mut line = vec![str_field(row, "id", "?").to_string()];
            for key in &keys {
                let cell = row
                    .get("cells")
                    .and_then(|c| c.get(key))
                    .unwrap_or(&Value::Null);
                line.push(short(&display_cell(cell), CELL_WIDTH));
            }
            line
        })
        .collect();
    (headers, table)
}

fn has_a_reminder(cell: &Value) -> bool {
    cell.get("reminder_id")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty())
}

async fn show_reminders(ctx: &Ctx, ws: &str, row: &mut Value) {
    let Some(cells) = row.get_mut("cells").and_then(Value::as_object_mut) else {
        return;
    };
    if !cells.values().any(has_a_reminder) {
        return;
    }
    let yours = match YourReminders::fetch(ctx, ws).await {
        Ok(yours) => Some(yours),
        Err(e) => {
            eprintln!("warning: the reminders of this row are shown as unknown ({e})");
            None
        }
    };
    let zone = local_zone();
    for cell in cells.values_mut() {
        let Some(cell) = cell.as_object_mut() else {
            continue;
        };
        if let Some(reminder) = shown_reminder(cell, yours.as_ref(), &zone) {
            cell.insert("reminder".into(), reminder);
        }
    }
}

fn has_a_body(row: &Value) -> bool {
    row.get("has_doc").and_then(Value::as_bool) == Some(true)
        || !str_field(row, "doc", "").is_empty()
}

async fn body_as_doc_get_prints_it(ctx: &Ctx, row_id: &str) -> Result<String> {
    let read = appf_doc::ops::get_markdown(ctx, &format!("{ROW_PREFIX}{row_id}")).await?;
    Ok(str_field(&read, "markdown", "").trim_end().to_string())
}

fn cells_in_the_order_of(keys: &[String], cells: &Map<String, Value>) -> Vec<Vec<String>> {
    let known = keys.iter().filter(|key| cells.contains_key(*key));
    let others = cells.keys().filter(|key| !keys.contains(key));
    known
        .chain(others)
        .map(|key| vec![key.clone(), display_cell(&cells[key])])
        .collect()
}

pub async fn get(ctx: &Ctx, ws: &str, db: &str, view: &str, row_id: &str) -> Result<()> {
    let ids = [row_id.to_string()];
    let (fields, found, look, open) = tokio::join!(
        fetch_fields(ctx, ws, db),
        details(ctx, ws, db, &ids, true),
        read_look(ctx, ws, row_id),
        OpenDatabase::open(ctx, ws, db)
    );
    let Some(mut row) = found?.into_iter().next() else {
        return Err(Error::Other(format!(
            "Row {row_id} was not found in database {db}."
        )));
    };
    let raw_fields = fields?.0;
    let keys = CellKeys::of_fields(&raw_fields);
    keys.settle(&mut row);
    let shown = fields_to_work_out(&raw_fields, ctx.json);
    let ids = [str_field(&row, "id", row_id).to_string()];
    let open = open?;
    let order = ids_of(&fields_in_view_order(&open, view).await);
    let book = Book::load(ctx, ws, open, &ids, &shown).await?;
    Shown {
        book: &book,
        db,
        fields: &shown,
        keys: &keys,
        as_json: ctx.json,
    }
    .put_into(&mut row);
    show_reminders(ctx, ws, &mut row).await;
    if has_a_body(&row) {
        match body_as_doc_get_prints_it(ctx, row_id).await {
            Ok(body) => row["doc"] = json!(body),
            Err(e) => eprintln!(
                "note: the body of this row could not be read block by block ({e}); \
                 it is shown as the text the server sends"
            ),
        }
    }
    let look = look.unwrap_or_default();
    if ctx.json {
        let (icon, cover) = look_json(&look);
        if let Some(row) = row.as_object_mut() {
            row.insert("icon".into(), icon);
            row.insert("cover".into(), cover);
        }
        print_json(&row);
        return Ok(());
    }
    println!("row {}", term_safe_line(str_field(&row, "id", row_id)));
    for line in look_lines(&look) {
        println!("{line}");
    }
    if let Some(cells) = row.get("cells").and_then(Value::as_object) {
        let in_view = cell_keys_of(&fields_of(&raw_fields, &order), &keys);
        print_table(&["FIELD", "VALUE"], &cells_in_the_order_of(&in_view, cells));
    }
    if let Some(doc) = row
        .get("doc")
        .and_then(Value::as_str)
        .filter(|d| !d.is_empty())
    {
        println!("\ndocument:\n{}", term_safe(doc));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(id: &str, primary: bool) -> DatabaseField {
        DatabaseField {
            id: id.into(),
            name: id.into(),
            field_type: 0,
            primary,
            option: Value::Null,
            options_by_type: Value::Null,
        }
    }

    fn strings(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn one_row_lists_its_cells_in_the_order_of_the_view_and_then_any_cell_of_no_known_field() {
        let cells = json!({"Done": false, "Due": "", "Name": "a", "Stray": 1, "Type": ""});
        let listed = cells_in_the_order_of(
            &strings(&["Name", "Due", "Type", "Done", "Gone"]),
            cells.as_object().expect("cells"),
        );
        let names: Vec<&str> = listed.iter().map(|line| line[0].as_str()).collect();
        assert_eq!(names, ["Name", "Due", "Type", "Done", "Stray"]);
    }

    #[test]
    fn a_row_has_a_body_to_read_when_the_server_says_so_or_sends_text_of_it() {
        assert!(has_a_body(&json!({"has_doc": true, "doc": ""})));
        assert!(has_a_body(&json!({"has_doc": false, "doc": "First line."})));
        assert!(!has_a_body(&json!({"has_doc": false, "doc": ""})));
        assert!(!has_a_body(&json!({"doc": null})));
    }

    #[test]
    fn number_fields_with_a_format_are_worked_out_and_plain_ones_are_not() {
        let raw = json!([
            {"id": "usd", "field_type_id": FIELD_TYPE_NUMBER, "type_option": {"format": 1}},
            {"id": "eur", "field_type_id": FIELD_TYPE_NUMBER, "type_option": {"format": "4"}},
            {"id": "plain", "field_type_id": FIELD_TYPE_NUMBER, "type_option": {"format": 0}},
            {"id": "bare", "field_type_id": FIELD_TYPE_NUMBER, "type_option": {}},
            {"id": "text", "field_type_id": FIELD_TYPE_RICH_TEXT, "type_option": {"format": 1}}
        ]);
        for as_json in [false, true] {
            assert_eq!(fields_to_work_out(&raw, as_json), ["usd", "eur"]);
        }
    }

    #[test]
    fn the_columns_of_a_view_follow_its_order_also_before_the_primary_field() {
        let fields = [
            field("name", true),
            field("due", false),
            field("paid", false),
        ];
        assert_eq!(
            columns_of(&fields, &strings(&["due", "name", "paid"]), &[]),
            ["due", "name", "paid"]
        );
        assert_eq!(
            columns_of(&fields, &strings(&["due", "paid"]), &strings(&["paid"])),
            ["name", "due"]
        );
        assert_eq!(
            columns_of(&fields, &strings(&["due", "name"]), &strings(&["name"])),
            ["due", "name"]
        );
    }

    #[test]
    fn dates_and_times_are_worked_out_for_the_table_and_left_raw_in_json() {
        let raw = json!([
            {"id": "due", "field_type_id": FIELD_TYPE_DATE_TIME},
            {"id": "made", "field_type_id": FIELD_TYPE_CREATED_TIME},
            {"id": "edited", "field_type_id": FIELD_TYPE_LAST_EDITED_TIME},
            {"id": "text", "field_type_id": FIELD_TYPE_RICH_TEXT}
        ]);
        assert_eq!(fields_to_work_out(&raw, false), ["due", "made", "edited"]);
        assert!(fields_to_work_out(&raw, true).is_empty());
    }

    #[test]
    fn a_date_cell_keeps_its_reminder_and_takes_the_text_of_the_web_app() {
        let mut cells = serde_json::Map::new();
        cells.insert(
            "Due".into(),
            json!({"start": "2026-12-18T15:30:00+00:00", "reminder_id": "r1"}),
        );
        cells.insert("Made".into(), json!("1787493600"));
        put_text(&mut cells, "Due", "Dec 18, 2026 15:30".into());
        put_text(&mut cells, "Made", "Aug 23, 2026".into());
        assert_eq!(
            cells["Due"],
            json!({"start": "2026-12-18T15:30:00+00:00", "reminder_id": "r1",
                "shown": "Dec 18, 2026 15:30"})
        );
        assert_eq!(cells["Made"], json!("Aug 23, 2026"));
    }

    #[test]
    fn the_table_shows_the_columns_in_the_order_it_is_given() {
        let fields = json!([
            {"id": "name", "name": "Name", "is_primary": true},
            {"id": "done", "name": "Done"},
            {"id": "due", "name": "Due"}
        ]);
        let keys = CellKeys::of_fields(&fields);
        let rows = [json!({"id": "row-1", "cells": {"Name": "A", "Done": true, "Due": "Dec 18"}})];
        let (headers, table) =
            rows_table(&fields, &keys, &strings(&["name", "due", "done"]), &rows);
        assert_eq!(headers, ["ROW", "Name", "Due", "Done"]);
        assert_eq!(table, [["row-1", "A", "Dec 18", "true"]]);
    }

    fn two_description_fields() -> Value {
        json!([
            {"id": "first1", "name": "Description", "is_primary": true},
            {"id": "second", "name": "Description"},
            {"id": "status", "name": "Status"}
        ])
    }

    fn rows_keyed_both_ways() -> Vec<Value> {
        let fields = two_description_fields();
        let keys = CellKeys::of_fields(&fields);
        let mut rows = vec![
            json!({"id": "row-1", "cells": {
                "Description": "Poster", "Description-second": "Labs 2, 5 and 6", "Status": "Done"
            }}),
            json!({"id": "row-2", "cells": {
                "Description": "Quiz", "Description-first1": "Exam", "Status": "Open"
            }}),
        ];
        rows.iter_mut().for_each(|row| keys.settle(row));
        rows
    }

    #[test]
    fn the_table_shows_each_of_two_fields_of_the_same_name_with_its_own_value_in_every_row() {
        let fields = two_description_fields();
        let keys = CellKeys::of_fields(&fields);
        let (headers, table) = rows_table(
            &fields,
            &keys,
            &strings(&["first1", "second", "status"]),
            &rows_keyed_both_ways(),
        );
        assert_eq!(
            headers,
            ["ROW", "Description", "Description-second", "Status"]
        );
        assert_eq!(
            table,
            [
                ["row-1", "Poster", "Labs 2, 5 and 6", "Done"],
                ["row-2", "Exam", "Quiz", "Open"]
            ]
        );
    }

    #[test]
    fn the_table_of_chosen_columns_shows_the_second_field_of_a_shared_name() {
        let fields = two_description_fields();
        let keys = CellKeys::of_fields(&fields);
        let (headers, table) = rows_table(
            &fields,
            &keys,
            &strings(&["second", "status"]),
            &rows_keyed_both_ways(),
        );
        assert_eq!(headers, ["ROW", "Description-second", "Status"]);
        assert_eq!(
            table,
            [
                ["row-1", "Labs 2, 5 and 6", "Done"],
                ["row-2", "Quiz", "Open"]
            ]
        );
    }

    #[test]
    fn chosen_columns_keep_the_cell_of_the_second_field_of_a_shared_name_in_json() {
        let fields = two_description_fields();
        let keys = CellKeys::of_fields(&fields);
        let kept = cell_keys_of(&fields_of(&fields, &strings(&["second"])), &keys);
        let mut rows = rows_keyed_both_ways();
        rows.iter_mut().for_each(|row| keep_cells(row, &kept));
        assert_eq!(
            rows[0]["cells"],
            json!({"Description-second": "Labs 2, 5 and 6"})
        );
        assert_eq!(rows[1]["cells"], json!({"Description-second": "Quiz"}));
    }
}
