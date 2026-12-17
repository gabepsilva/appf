use appf_share::{page_of, request_id_of, request_rows, status_word};
use serde_json::json;

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const PAGE: &str = "a0000005-0000-4000-8000-000000000005";
const REQUEST: &str = "c0000001-0000-4000-8000-000000000001";

#[test]
fn a_page_to_ask_for_is_a_view_id_or_the_link_of_the_page() {
    assert_eq!(page_of(PAGE).unwrap(), (None, PAGE.to_string()));
    assert_eq!(
        page_of(&format!(
            "https://appflowy.example.com/app/{WS}/{PAGE}?blockId=x"
        ))
        .unwrap(),
        (Some(WS.to_string()), PAGE.to_string())
    );
    assert!(page_of("General/Notes").is_err());
    assert!(page_of(&format!("https://appflowy.example.com/app/{WS}")).is_err());
}

#[test]
fn a_request_is_its_id_or_the_approve_link_of_the_email() {
    assert_eq!(request_id_of(REQUEST).unwrap(), REQUEST);
    for link in [
        format!("https://appflowy.example.com/app/approve-request?request_id={REQUEST}"),
        format!("https://appflowy.example.com/app/approve-request?request_id&#x3D;{REQUEST}"),
        format!("https://appflowy.example.com/app/approve-request?request_id%3D{REQUEST}&x=1"),
    ] {
        assert_eq!(request_id_of(&link).unwrap(), REQUEST, "{link}");
    }
    assert!(request_id_of("https://appflowy.example.com/app/approve-request").is_err());
}

#[test]
fn the_request_list_keeps_only_access_requests() {
    let notifications = vec![
        json!({"type": "mention", "view_id": PAGE, "metadata": {}}),
        json!({
            "type": "access_request", "view_id": PAGE, "created_at": "2026-01-02T03:04:05Z",
            "metadata": {"requester_name": "user@example.com", "page_name": "Notes"}
        }),
    ];
    assert_eq!(
        request_rows(&notifications),
        vec![vec![
            "2026-01-02 03:04".to_string(),
            "user@example.com".into(),
            PAGE.into(),
            "Notes".into()
        ]]
    );
    assert_eq!(status_word(0), "pending");
    assert_eq!(status_word(2), "declined");
}
