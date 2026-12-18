use appf_core::checks::{check_web_address, web_address_with_scheme};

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
