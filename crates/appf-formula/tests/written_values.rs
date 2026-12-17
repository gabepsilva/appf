use appf_formula::{
    compare_for_sort, Clock, DateStyle, DateValue, Moment, NumberFormat, TimeStyle,
};

#[test]
fn a_number_is_written_in_the_format_of_its_field() {
    for (name, number, wanted) in [
        ("number", 1234.5, "1234.5"),
        ("usd", 1234.5, "$1,234.5"),
        ("eur", 1234.5, "€1.234,5"),
        ("percent", 0.125, "12.5%"),
        ("inr", 1234567.0, "₹12,34,567"),
    ] {
        let format = NumberFormat::from_name(name).expect(name);
        assert_eq!(format.write(number), wanted, "{name}");
        assert_eq!(format.name(), name);
        assert_eq!(NumberFormat::from_id(format.id()), format);
    }
    assert!(NumberFormat::from_name("gold").is_none());
    assert_eq!(NumberFormat::from_id(999), NumberFormat::PLAIN);
}

#[test]
fn a_date_is_written_in_the_style_of_the_reader() {
    let clock = Clock::at(Moment::from_seconds(0), "America/Sao_Paulo").expect("a clock");
    let date = DateValue::single(Moment::from_seconds(1_797_336_000), true);
    let iso = DateStyle::from_id(2).expect("a style");
    let hours = TimeStyle::from_id(1).expect("a style");
    assert_eq!(clock.styled(&date, iso, hours), "2026-12-15 09:00");
    let day = DateValue::single(date.start, false);
    assert_eq!(clock.styled(&day, iso, hours), "2026-12-15");
}

#[test]
fn texts_sort_by_letters_and_numbers_not_by_case_or_accent() {
    let mut names = ["item 10", "Zebra", "Item 2", "émile", "Eva"];
    names.sort_by(|a, b| compare_for_sort(a, b));
    assert_eq!(names, ["émile", "Eva", "Item 2", "item 10", "Zebra"]);
}
