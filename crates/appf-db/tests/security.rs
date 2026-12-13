use appf_core::{AppFlowyClient, Ctx};
use appf_db::resolve_database;
use httpmock::prelude::*;
use serde_json::{json, Value};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const DB: &str = "a0000002-0000-4000-8000-000000000002";
const VIEW: &str = "a0000003-0000-4000-8000-000000000003";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"data": data, "code": 0, "message": "ok"})
}

async fn mock_db_list(server: &MockServer, database_id: &str) {
    let database_id = database_id.to_string();
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database"));
            then.status(200).json_body(ok(json!([
                {"id": database_id, "views": [{"view_id": VIEW, "name": "Grid", "layout": 1}]}
            ])));
        })
        .await;
}

#[tokio::test]
async fn database_id_from_the_server_that_would_leave_its_path_segment_is_refused() {
    for hostile in [
        "../../admin",
        "a/b",
        "a\\b",
        "a?x=1",
        "a#frag",
        "%2e%2e",
        "..",
        ".",
    ] {
        let server = MockServer::start_async().await;
        mock_db_list(&server, hostile).await;
        let ctx = ctx(&server).await;
        let err = resolve_database(&ctx, WS, VIEW).await.expect_err("refused");
        let text = err.to_string();
        assert!(text.contains("database id"), "{hostile:?}: {text}");
        assert!(
            text.contains("cannot go into a request path"),
            "{hostile:?}: {text}"
        );
    }
}

#[tokio::test]
async fn ordinary_database_id_from_the_server_still_resolves() {
    let server = MockServer::start_async().await;
    mock_db_list(&server, DB).await;
    let ctx = ctx(&server).await;
    assert_eq!(resolve_database(&ctx, WS, VIEW).await.unwrap(), DB);
    assert_eq!(resolve_database(&ctx, WS, DB).await.unwrap(), DB);
}

const CONTAINER: &str = "5d7b1c1e-0a57-4a5c-9a5e-3f1f6a1d2b01";
const PAGE: &str = "5d7b1c1e-0a57-4a5c-9a5e-3f1f6a1d2b02";
const UNKNOWN: &str = "5d7b1c1e-0a57-4a5c-9a5e-3f1f6a1d2b03";

async fn mock_folder(server: &MockServer, container_extra: Value) {
    let inner = json!({"view_id": VIEW, "name": "Grid", "layout": 1, "extra": {"database_id": DB}, "children": []});
    server
        .mock_async(move |when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(json!({
                "view_id": WS, "name": "Workspace", "layout": 0, "children": [
                    {"view_id": PAGE, "name": "Notes", "layout": 0, "extra": {}, "children": [inner.clone()]},
                    {"view_id": CONTAINER, "name": "Bugs", "layout": 1, "extra": container_extra, "children": [inner]}
                ]
            })));
        })
        .await;
}

#[tokio::test]
async fn the_view_id_of_the_database_above_its_grid_leads_to_the_database() {
    let server = MockServer::start_async().await;
    mock_db_list(&server, DB).await;
    mock_folder(
        &server,
        json!({"is_database_container": true, "database_id": DB}),
    )
    .await;
    let ctx = ctx(&server).await;
    assert_eq!(resolve_database(&ctx, WS, CONTAINER).await.unwrap(), DB);
}

#[tokio::test]
async fn the_id_of_a_view_that_names_no_database_is_refused_and_not_guessed() {
    let server = MockServer::start_async().await;
    mock_db_list(&server, DB).await;
    mock_folder(&server, json!({})).await;
    let ctx = ctx(&server).await;
    for (id, layout) in [(PAGE, "page"), (CONTAINER, "grid")] {
        let err = resolve_database(&ctx, WS, id)
            .await
            .expect_err("refused")
            .to_string();
        assert_eq!(
            err,
            format!(
                "'{id}' is the id of a {layout}, and it names no database. Give the PATH of the database, \
                 or an id from `appf db list`."
            )
        );
    }
}

#[tokio::test]
async fn an_id_that_is_in_no_list_is_still_sent_as_a_database_id() {
    let server = MockServer::start_async().await;
    mock_db_list(&server, DB).await;
    mock_folder(&server, json!({})).await;
    let ctx = ctx(&server).await;
    assert_eq!(resolve_database(&ctx, WS, UNKNOWN).await.unwrap(), UNKNOWN);
}
