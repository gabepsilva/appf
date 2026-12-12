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
            when.method(GET).path(format!("/api/workspace/{WS}/database"));
            then.status(200).json_body(ok(json!([
                {"id": database_id, "views": [{"view_id": VIEW, "name": "Grid", "layout": 1}]}
            ])));
        })
        .await;
}

#[tokio::test]
async fn database_id_from_the_server_that_would_leave_its_path_segment_is_refused() {
    for hostile in ["../../admin", "a/b", "a\\b", "a?x=1", "a#frag", "%2e%2e", "..", "."] {
        let server = MockServer::start_async().await;
        mock_db_list(&server, hostile).await;
        let ctx = ctx(&server).await;
        let err = resolve_database(&ctx, WS, VIEW).await.expect_err("refused");
        let text = err.to_string();
        assert!(text.contains("database id"), "{hostile:?}: {text}");
        assert!(text.contains("cannot go into a request path"), "{hostile:?}: {text}");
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
