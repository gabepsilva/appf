use appf_core::{AppFlowyClient, Ctx};
use appf_doc::ops;
use httpmock::prelude::*;
use httpmock::Mock;
use serde_json::{json, Value};

mod common;
use common::*;

const CAN_VIEW: i64 = 10;
const CAN_COMMENT: i64 = 20;
const CAN_EDIT: i64 = 30;
const REFUSAL: &str = "Guest user 1 cannot access workspace view through the regular endpoint";

async fn guest(server: &MockServer, shared: Value) -> Ctx {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/view/{DOC}"));
            then.status(403)
                .json_body(json!({"code": 1012, "message": REFUSAL}));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(
                json!({"view_id": WS, "name": "Workspace", "children": []}),
            ));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/sharing/workspace/{WS}/view/{WS}"))
                .query_param("depth", "50");
            then.status(200)
                .json_body(ok(json!({"view_id": WS, "children": shared})));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn page(access_level: i64, is_locked: bool) -> Value {
    json!([{
        "view_id": "parent", "name": "Parent", "access_level": access_level, "children": [
            {"view_id": DOC, "name": "Plan", "layout": 0, "access_level": access_level,
             "is_locked": is_locked, "children": []},
        ],
    }])
}

async fn append_block(server: &MockServer) -> Mock<'_> {
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/page-view/{DOC}/append-block"));
            then.status(200).json_body(ok(json!(null)));
        })
        .await
}

#[tokio::test]
async fn a_guest_who_can_edit_writes_to_the_shared_page() {
    let server = MockServer::start_async().await;
    let ctx = guest(&server, page(CAN_EDIT, false)).await;
    let append = append_block(&server).await;
    ops::append(&ctx, DOC, "From the guest").await.unwrap();
    append.assert_calls_async(1).await;
}

#[tokio::test]
async fn a_guest_names_a_shared_page_by_its_path() {
    let server = MockServer::start_async().await;
    let ctx = guest(&server, page(CAN_EDIT, false)).await;
    let append = append_block(&server).await;
    ops::append(&ctx, "Parent/Plan", "From the guest")
        .await
        .unwrap();
    append.assert_calls_async(1).await;
}

#[tokio::test]
async fn a_guest_who_can_only_view_or_comment_is_told_so_and_nothing_is_sent() {
    for level in [CAN_VIEW, CAN_COMMENT] {
        let server = MockServer::start_async().await;
        let ctx = guest(&server, page(level, false)).await;
        let append = append_block(&server).await;
        let refused = ops::append(&ctx, DOC, "x").await.unwrap_err().to_string();
        assert!(refused.contains("not to edit"), "{refused}");
        append.assert_calls_async(0).await;
    }
}

#[tokio::test]
async fn a_locked_page_refuses_a_guest_who_can_edit() {
    let server = MockServer::start_async().await;
    let ctx = guest(&server, page(CAN_EDIT, true)).await;
    let append = append_block(&server).await;
    let refused = ops::append(&ctx, DOC, "x").await.unwrap_err().to_string();
    assert!(refused.contains("is locked"), "{refused}");
    append.assert_calls_async(0).await;
}

#[tokio::test]
async fn a_page_not_shared_with_the_guest_keeps_the_refusal_of_the_server() {
    let server = MockServer::start_async().await;
    let ctx = guest(&server, json!([])).await;
    let append = append_block(&server).await;
    let refused = ops::append(&ctx, DOC, "x").await.unwrap_err().to_string();
    assert!(refused.contains(REFUSAL), "{refused}");
    append.assert_calls_async(0).await;
}
