use appf_core::Error;

#[test]
fn a_record_the_server_does_not_find_is_not_found() {
    assert!(Error::api("Record not found", Some(200), Some(-2)).is_not_found());
    assert!(Error::api("not found", Some(404), Some(1012)).is_not_found());
    assert!(Error::NonJsonBody {
        status: 404,
        body_snippet: String::new()
    }
    .is_not_found());
}

#[test]
fn other_errors_are_not_a_missing_record() {
    assert!(!Error::api("not allowed", Some(403), Some(1012)).is_not_found());
    assert!(!Error::api("busy", Some(200), Some(-1)).is_not_found());
    assert!(!Error::Other("Record not found".into()).is_not_found());
}
