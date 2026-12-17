use appf_core::{AppFlowyClient, Ctx};
use appf_share::{check_ids, inbox_act, inbox_list, notification_row, what, Action, Tab};
use httpmock::prelude::*;
use serde_json::{json, Value};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const PAGE: &str = "a0000005-0000-4000-8000-000000000005";
const FIRST: &str = "b0000001-0000-4000-8000-000000000001";
const SECOND: &str = "b0000002-0000-4000-8000-000000000002";
const STRANGER: &str = "b0000009-0000-4000-8000-000000000009";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn path(end: &str) -> String {
    format!("/api/workspace/{WS}/notifications{end}")
}

fn mention(id: &str, is_read: bool) -> Value {
    json!({
        "id": id, "workspace_id": WS, "type": "mention", "view_id": PAGE,
        "metadata": {"actor_name": "Ada", "page_name": "Plan", "workspace_name": "Team"},
        "is_read": is_read, "is_archived": false, "created_at": "2026-12-17T15:05:32.340070Z"
    })
}

fn page(items: Vec<Value>, has_more: bool) -> Value {
    json!({"code": 0, "message": "ok", "data": {
        "notifications": items, "has_more": has_more, "unread_count": 1
    }})
}

fn inbox(server: &MockServer, items: Vec<Value>) {
    server.mock(|when, then| {
        when.method(GET)
            .path(path(""))
            .query_param_missing("archived");
        then.status(200).json_body(page(items, false));
    });
}

fn archive(server: &MockServer, items: Vec<Value>) {
    server.mock(|when, then| {
        when.method(GET)
            .path(path(""))
            .query_param("archived", "true");
        then.status(200).json_body(page(items, false));
    });
}

fn done() -> Value {
    json!({"code": 0, "message": "ok"})
}

#[test]
fn a_row_marks_an_unread_notification_and_shows_who_and_where() {
    assert_eq!(
        notification_row(&mention(FIRST, false)),
        ["*", FIRST, "2026-12-17 15:05", "mention", "Ada", "Plan"]
    );
    assert_eq!(notification_row(&mention(FIRST, true))[0], "");
}

#[test]
fn a_notification_without_a_page_shows_its_workspace() {
    let invite = json!({"id": FIRST, "type": "workspace_invite", "is_read": false,
        "metadata": {"inviter_name": "Ada", "workspace_name": "Team"}});
    let row = notification_row(&invite);
    assert_eq!(row[3], "workspace invite");
    assert_eq!(row[4], "Ada");
    assert_eq!(row[5], "Team");
}

#[test]
fn a_change_of_access_says_the_new_access() {
    let changed = json!({"type": "page_permission_changed",
        "metadata": {"new_access_level": "View and Comment"}});
    assert_eq!(what(&changed), "page permission changed: View and Comment");
}

#[test]
fn ids_must_be_notification_ids_that_are_listed() {
    let known = vec![mention(FIRST, false)];
    assert!(check_ids(&[FIRST.into()], &known).is_ok());
    assert!(check_ids(&[FIRST.to_uppercase()], &known).is_ok());
    let not_an_id = check_ids(&["nope".into()], &known).unwrap_err();
    assert!(not_an_id.to_string().contains("not a notification id"));
    let unknown = check_ids(&[FIRST.into(), STRANGER.into()], &known).unwrap_err();
    assert!(unknown.to_string().contains(STRANGER));
    assert!(!unknown.to_string().contains(FIRST));
}

#[tokio::test]
async fn the_list_asks_for_the_tab_and_pages_with_an_offset() {
    let server = MockServer::start_async().await;
    let first = server.mock(|when, then| {
        when.method(GET)
            .path(path(""))
            .query_param("unread_only", "true")
            .query_param("offset", "0")
            .query_param("limit", "3");
        then.status(200).json_body(page(
            vec![mention(FIRST, false), mention(SECOND, false)],
            true,
        ));
    });
    let second = server.mock(|when, then| {
        when.method(GET)
            .path(path(""))
            .query_param("unread_only", "true")
            .query_param("offset", "2")
            .query_param("limit", "1");
        then.status(200)
            .json_body(page(vec![mention(STRANGER, false)], true));
    });
    let c = ctx(&server).await;
    inbox_list(&c, Tab::Unread, 3).await.unwrap();
    first.assert();
    second.assert();
}

#[tokio::test]
async fn reading_one_sends_its_id_after_finding_it() {
    let server = MockServer::start_async().await;
    inbox(&server, vec![mention(FIRST, false)]);
    archive(&server, vec![mention(SECOND, true)]);
    let read = server.mock(|when, then| {
        when.method(POST)
            .path(path("/read"))
            .json_body(json!({"ids": [SECOND]}));
        then.status(200).json_body(done());
    });
    let c = ctx(&server).await;
    inbox_act(&c, Action::Read, &[SECOND.into()], false)
        .await
        .unwrap();
    read.assert();
}

#[tokio::test]
async fn an_unknown_id_changes_nothing() {
    let server = MockServer::start_async().await;
    inbox(&server, vec![mention(FIRST, false)]);
    archive(&server, vec![]);
    let archived = server.mock(|when, then| {
        when.method(POST).path(path("/archive"));
        then.status(200).json_body(done());
    });
    let c = ctx(&server).await;
    let error = inbox_act(&c, Action::Archive, &[FIRST.into(), STRANGER.into()], false)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Nothing was changed"));
    assert_eq!(archived.calls(), 0);
}

#[tokio::test]
async fn archive_all_uses_the_archive_all_request() {
    let server = MockServer::start_async().await;
    inbox(&server, vec![mention(FIRST, true)]);
    let all = server.mock(|when, then| {
        when.method(POST)
            .path(path("/archive-all"))
            .json_body(json!({}));
        then.status(200).json_body(done());
    });
    let c = ctx(&server).await;
    inbox_act(&c, Action::Archive, &[], true).await.unwrap();
    all.assert();
}

#[tokio::test]
async fn read_all_with_nothing_unread_sends_nothing() {
    let server = MockServer::start_async().await;
    inbox(&server, vec![mention(FIRST, true)]);
    let all = server.mock(|when, then| {
        when.method(POST).path(path("/read-all"));
        then.status(200).json_body(done());
    });
    let c = ctx(&server).await;
    inbox_act(&c, Action::Read, &[], true).await.unwrap();
    assert_eq!(all.calls(), 0);
}
