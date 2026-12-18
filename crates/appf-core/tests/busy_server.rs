use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use appf_core::{AppFlowyClient, Error};
use httpmock::prelude::*;
use httpmock::HttpMockResponse;
use reqwest::Method;
use serde_json::json;

const BUSY: &str =
    "permission resolver is busy: object mapping for made-up-page was invalidated while loading";

fn answer(body: serde_json::Value) -> HttpMockResponse {
    HttpMockResponse::builder()
        .status(200)
        .header("content-type", "application/json")
        .body(body.to_string())
        .build()
}

async fn server_busy_for(
    method: httpmock::Method,
    busy_answers: usize,
) -> (MockServer, Arc<AtomicUsize>) {
    let server = MockServer::start_async().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    server
        .mock_async(move |when, then| {
            when.method(method).path("/api/made-up");
            then.respond_with(move |_| {
                if seen.fetch_add(1, Ordering::SeqCst) < busy_answers {
                    answer(json!({"code": 1079, "message": BUSY}))
                } else {
                    answer(json!({"code": 0, "message": "", "data": {"shared_with": []}}))
                }
            });
        })
        .await;
    (server, calls)
}

#[tokio::test]
async fn a_read_answered_with_busy_is_sent_again_until_it_succeeds() {
    let (server, calls) = server_busy_for(GET, 2).await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    let data = client
        .request(Method::GET, "/api/made-up", None, None)
        .await
        .unwrap();
    assert_eq!(data, json!({"shared_with": []}));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn a_read_that_stays_busy_fails_with_the_server_message_after_four_tries() {
    let (server, calls) = server_busy_for(GET, usize::MAX).await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    let error = client
        .request(Method::GET, "/api/made-up", None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, Error::Api { code: Some(1079), message, .. } if message.starts_with(BUSY)),
        "{error}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn a_write_answered_with_busy_is_not_sent_again() {
    let (server, calls) = server_busy_for(POST, 1).await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    let error = client
        .request(
            Method::POST,
            "/api/made-up",
            None,
            Some(json!({"name": "x"})),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            &error,
            Error::Api {
                code: Some(1079),
                ..
            }
        ),
        "{error}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
