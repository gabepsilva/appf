use appf_core::checks::{check_emoji, check_web_address, web_address_with_scheme};

#[test]
fn a_linked_image_needs_a_web_address() {
    assert!(check_web_address("https://example.com/a.png").is_ok());
    assert!(check_web_address("HTTP://example.com").is_ok());
    for wrong in [
        "ftp://example.com",
        "example.com",
        "https://",
        "https:///a",
        "https://a b",
    ] {
        assert!(check_web_address(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn a_bare_web_address_gets_https_in_front() {
    for (given, made) in [
        ("www.example.com", "https://www.example.com"),
        ("example.com/a?b=c", "https://example.com/a?b=c"),
        ("https://example.com", "https://example.com"),
        ("HTTP://example.com", "HTTP://example.com"),
        ("example.com", "https://example.com"),
        ("example.com/path", "https://example.com/path"),
        ("192.168.1.1:8080", "https://192.168.1.1:8080"),
    ] {
        assert_eq!(web_address_with_scheme(given).unwrap(), made, "{given}");
    }
    for wrong in [
        "",
        "localhost",
        "a b.com",
        "ftp://example.com",
        ".com",
        "/a.b",
        "https://",
    ] {
        assert!(web_address_with_scheme(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn a_mail_address_or_a_scheme_before_the_first_dot_gets_no_https_in_front() {
    for wrong in [
        "mailto:x@example.com",
        "user@example.com",
        "user:secret@example.com",
        "javascript:alert(1).x",
        "javascript:void(0)",
    ] {
        let err = web_address_with_scheme(wrong).expect_err(wrong).to_string();
        assert!(!err.contains("https://mailto"), "{err}");
        assert!(err.contains("is not a web address"), "{wrong}: {err}");
    }
}

#[test]
fn one_emoji_of_any_shape_is_one_emoji() {
    for emoji in [
        "💡",
        "😀",
        "🫠",
        "❤️",
        "☺️",
        "©️",
        "👍🏽",
        "👩🏽‍💻",
        "👨‍👩‍👧",
        "🏳️‍🌈",
        "🇧🇷",
        "1️⃣",
        "#️⃣",
        "*️⃣",
        "🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}",
    ] {
        assert!(check_emoji(emoji).is_ok(), "{emoji:?}");
    }
}

#[test]
fn two_emoji_letters_or_an_emoji_with_letters_are_not_one_emoji() {
    for text in [
        "💡💡",
        "日本",
        "café",
        "a💡",
        "💡a",
        "é",
        "1",
        "🇧",
        "🇧🇷🇧",
        "😀 😀",
        "😀\u{200d}",
        "\u{200d}😀",
        "\u{fe0f}",
        "🏽",
        "\u{1fb00}",
        "1\u{20e3}x",
        "",
    ] {
        assert!(check_emoji(text).is_err(), "{text:?}");
    }
}
