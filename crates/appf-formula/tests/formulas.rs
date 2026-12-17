use appf_formula::{Clock, Column, Content, DateValue, Kind, Moment, Table, Value};

const NOON: i64 = 1_797_336_000;

fn column(id: &str, name: &str, content: Content) -> Column {
    Column {
        id: id.into(),
        name: name.into(),
        content,
    }
}

fn table() -> Table {
    let plain = |id: &str, name: &str, kind: Kind| column(id, name, Content::Plain(kind));
    let formula =
        |id: &str, name: &str, source: &str| column(id, name, Content::Formula(source.into()));
    Table::new(vec![
        plain("n", "Name", Kind::Text),
        plain("p", "Price", Kind::Number),
        plain("b", "Blank", Kind::Number),
        plain("d", "Due", Kind::Date),
        plain("o", "Done", Kind::Boolean),
        plain("t", "Tags", Kind::list_of(Kind::Text)),
        formula("f", "Twice", "prop(\"p\") * 2"),
        formula("g", "Round trip", "prop(\"h\")"),
        formula("h", "Back", "prop(\"g\")"),
    ])
}

fn cell(column: &Column) -> Value {
    match column.id.as_str() {
        "n" => Value::text("Ada Lovelace"),
        "p" => Value::Number(12.5),
        "d" => Value::Date(DateValue::single(Moment::from_seconds(NOON), false)),
        "o" => Value::Boolean(true),
        "t" => Value::List(vec![Value::text("red"), Value::text("blue")]),
        _ => Value::Nothing,
    }
}

fn result(source: &str) -> Result<Value, String> {
    let clock = Clock::at(Moment::from_seconds(NOON), "UTC").expect("a clock");
    let mut table = table();
    let formula = table.compile(source, None).map_err(|f| f.to_string())?;
    table
        .calculate(&formula, "row-1", &clock, &cell)
        .map_err(|f| f.to_string())
}

fn shown(source: &str) -> String {
    let clock = Clock::at(Moment::from_seconds(NOON), "UTC").expect("a clock");
    match result(source) {
        Ok(value) => value.as_text(&clock).into_owned(),
        Err(fault) => format!("fault: {fault}"),
    }
}

#[test]
fn numbers_texts_and_signs_are_calculated() {
    for (source, wanted) in [
        ("1 + 2 * 3", "7"),
        ("(1 + 2) * 3", "9"),
        ("2 ^ 3 ^ 2", "512"),
        ("-7 % 3", "-1"),
        ("prop(\"Price\") * 2", "25"),
        ("prop(\"Twice\") + 1", "26"),
        ("round(2.345, 2)", "2.35"),
        ("sum(1, 2, 3)", "6"),
        ("median(1, 9, 3)", "3"),
        ("\"a\" + 1", "a1"),
        ("upper(prop(\"Name\"))", "ADA LOVELACE"),
        ("length(prop(\"Name\"))", "12"),
        ("substring(\"formula\", 0, 4)", "form"),
        ("replaceAll(\"a-b-c\", \"-\", \"+\")", "a+b+c"),
        ("join(prop(\"Tags\"), \" & \")", "red & blue"),
        ("id()", "row-1"),
    ] {
        assert_eq!(shown(source), wanted, "{source}");
    }
}

#[test]
fn conditions_names_and_lists_are_calculated() {
    for (source, wanted) in [
        ("if(prop(\"Done\"), \"yes\", \"no\")", "yes"),
        ("prop(\"Price\") > 10 and not prop(\"Done\")", "false"),
        ("ifs(false, 1, true, 2, 3)", "2"),
        ("let(x, 4, x * x)", "16"),
        ("empty(prop(\"Blank\"))", "true"),
        ("length(filter([1, 2, 3, 4], current > 2))", "2"),
        ("sum(map([1, 2, 3], current * 10))", "60"),
        ("includes(prop(\"Tags\"), \"red\")", "true"),
        ("first(sort([3, 1, 2]))", "1"),
    ] {
        assert_eq!(shown(source), wanted, "{source}");
    }
}

#[test]
fn dates_are_calculated_by_the_clock_of_the_reader() {
    for (source, wanted) in [
        ("formatDate(prop(\"Due\"), \"YYYY-MM-DD\")", "2026-12-15"),
        (
            "formatDate(dateAdd(prop(\"Due\"), 1, \"months\"), \"YYYY-MM-DD\")",
            "2027-01-15",
        ),
        (
            "dateBetween(parseDate(\"2026-12-24\"), today(), \"days\")",
            "9",
        ),
        ("year(prop(\"Due\"))", "2026"),
        ("date(prop(\"Due\"))", "15"),
        (
            "formatDate(dateAdd(parseDate(\"2026-01-31\"), 1, \"months\"), \"MM-DD\")",
            "02-28",
        ),
    ] {
        assert_eq!(shown(source), wanted, "{source}");
    }
}

#[test]
fn a_faulty_formula_says_what_is_wrong_and_where() {
    for (source, part) in [
        ("prop(\"Colour\")", "There is no field \"Colour\""),
        ("1 +", "fault"),
        ("nothingLikeThis(1)", "nothingLikeThis"),
        ("length(1)", "fault"),
        ("prop(\"Round trip\")", "fault"),
    ] {
        let told = shown(source);
        assert!(told.starts_with("fault: "), "{source}: {told}");
        assert!(told.contains(part), "{source}: {told}");
    }
}

#[test]
fn a_formula_that_never_ends_is_stopped() {
    let mut source = String::from("[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]");
    for _ in 0..9 {
        source = format!("flat(map({source}, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]))");
    }
    assert!(result(&format!("length({source})")).is_err());
    assert!(result("length(repeat(repeat(\"aaaaaaaaaa\", 100000), 100000))").is_err());
}

#[test]
fn fields_are_written_by_id_and_read_by_name() {
    let table = table();
    let by_id = table.with_ids("prop(\"Price\") + length(\"Price\")");
    assert_eq!(by_id, "prop(\"p\") + length(\"Price\")");
    assert_eq!(
        table.with_names(&by_id),
        "prop(\"Price\") + length(\"Price\")"
    );
    assert_eq!(table.columns_in("prop(\"p\") + prop(\"Name\")"), ["p", "n"]);
}

#[test]
fn the_kind_of_a_result_is_known_before_it_is_calculated() {
    let mut table = table();
    for (source, kind) in [
        ("prop(\"Price\") * 2", Kind::Number),
        ("prop(\"Price\") > 2", Kind::Boolean),
        ("dateAdd(prop(\"Due\"), 1, \"days\")", Kind::Date),
        ("prop(\"Name\") + \"!\"", Kind::Text),
    ] {
        let formula = table.compile(source, None).expect(source);
        assert_eq!(formula.kind, kind, "{source}");
    }
}
