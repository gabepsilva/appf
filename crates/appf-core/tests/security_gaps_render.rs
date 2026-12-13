use std::borrow::Cow;

use appf_core::output::{table_lines, term_safe, term_safe_line};

const REPLACED: char = '\u{fffd}';

fn replaced_once(hostile: char) {
    let text = format!("left{hostile}right");
    assert_eq!(
        term_safe(&text),
        format!("left{REPLACED}right"),
        "U+{:04X}",
        hostile as u32
    );
}

#[test]
fn term_safe_replaces_every_bidirectional_control_character() {
    for hostile in [
        '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}',
        '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ] {
        replaced_once(hostile);
    }
}

#[test]
fn term_safe_replaces_invisible_format_characters_that_hide_text() {
    for hostile in [
        '\u{180E}',
        '\u{2060}',
        '\u{2061}',
        '\u{2064}',
        '\u{206A}',
        '\u{206F}',
        '\u{FEFF}',
        '\u{FFF9}',
        '\u{FFFA}',
        '\u{FFFB}',
        '\u{1D173}',
        '\u{1D17A}',
        '\u{E0001}',
        '\u{E0020}',
        '\u{E0041}',
        '\u{E007F}',
    ] {
        replaced_once(hostile);
    }
}

#[test]
fn term_safe_shows_a_file_name_with_a_right_to_left_override_in_its_stored_order() {
    assert_eq!(
        term_safe("invoice\u{202E}fdp.exe"),
        format!("invoice{REPLACED}fdp.exe")
    );
}

#[test]
fn term_safe_keeps_right_to_left_text_emoji_joiners_and_persian_non_joiners() {
    let plain =
        "שלום עולם مرحبا می\u{200C}خواهم 👨\u{200D}👩\u{200D}👧 ❤\u{FE0F} soft\u{00AD}hyphen";
    let got = term_safe(plain);
    assert!(matches!(got, Cow::Borrowed(_)));
    assert_eq!(got, plain);
}

#[test]
fn term_safe_line_replaces_bidirectional_controls_too() {
    assert_eq!(
        term_safe_line("one\u{2067}two\nthree"),
        format!("one{REPLACED}two three")
    );
}

#[test]
fn table_cell_with_a_right_to_left_override_is_shown_in_its_stored_order() {
    let rows = vec![vec!["a\u{202E}b".to_string(), "c".to_string()]];
    let lines = table_lines(&["NAME", "ID"], &rows);
    assert!(
        lines.iter().all(|line| !line.contains('\u{202E}')),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains(REPLACED)),
        "{lines:?}"
    );
}
