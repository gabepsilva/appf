use appf_core::client::MULTIPART_CHUNK_SIZE_BYTES;
use appf_core::{AppFlowyClient, Ctx};
use httpmock::prelude::*;
use serde_json::json;

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const PAGE: &str = "a000000a-0000-4000-8000-00000000000a";
const FID: &str = "abc_DEF-1=.";
const FID_ENC: &str = "abc_DEF-1%3D.";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, false, Some(WS.into()))
}

fn ok(data: serde_json::Value) -> serde_json::Value {
    json!({"code": 0, "message": "ok", "data": data})
}

#[tokio::test]
async fn upload_small_file_is_one_put_with_content_type() {
    let server = MockServer::start_async().await;
    let put = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/file_storage/{WS}/v1/blob/{PAGE}"))
                .header("content-type", "text/plain")
                .body("hello");
            then.status(200).json_body(ok(json!({"file_id": FID})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello").unwrap();
    let ctx = ctx(&server).await;
    appf_file::upload(&ctx, &file, PAGE, None).await.unwrap();
    put.assert_async().await;
}

#[tokio::test]
async fn upload_big_file_uses_multipart() {
    let server = MockServer::start_async().await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST).path(format!("/api/file_storage/{WS}/create_upload"));
            then.status(200).json_body(ok(json!({"upload_id": "u1"})));
        })
        .await;
    let part = server
        .mock_async(|when, then| {
            when.method(PUT).path_includes("/upload_part/");
            then.status(200).json_body(ok(json!({"e_tag": "e1"})));
        })
        .await;
    let complete = server
        .mock_async(|when, then| {
            when.method(PUT).path(format!("/api/file_storage/{WS}/complete_upload"));
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.bin");
    std::fs::write(&file, vec![7u8; MULTIPART_CHUNK_SIZE_BYTES + 10]).unwrap();
    let ctx = ctx(&server).await;
    appf_file::upload(&ctx, &file, PAGE, Some("application/x-test")).await.unwrap();
    create.assert_async().await;
    assert_eq!(part.calls_async().await, 2);
    complete.assert_async().await;
}

#[tokio::test]
async fn download_writes_bytes_and_refuses_overwrite() {
    let server = MockServer::start_async().await;
    let get = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/file_storage/{WS}/v1/blob/{PAGE}/{FID_ENC}"));
            then.status(200).header("content-type", "text/plain").body("data!");
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.txt");
    let ctx = ctx(&server).await;
    appf_file::download(&ctx, PAGE, Some(FID), &out, false).await.unwrap();
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "data!");
    let err = appf_file::download(&ctx, PAGE, Some(FID), &out, false).await.unwrap_err();
    assert!(err.to_string().contains("--force"));
    appf_file::download(&ctx, PAGE, Some(FID), &out, true).await.unwrap();
    assert_eq!(get.calls_async().await, 2);
}

#[tokio::test]
async fn download_from_full_url() {
    let server = MockServer::start_async().await;
    let get = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/file_storage/{WS}/v1/blob/{PAGE}/{FID_ENC}"));
            then.status(200).body("x");
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("o");
    let url = format!(
        "{}/api/file_storage/{WS}/v1/blob/{PAGE}/abc_DEF-1%3D.",
        server.base_url()
    );
    let ctx = ctx(&server).await;
    appf_file::download(&ctx, &url, None, &out, false).await.unwrap();
    get.assert_async().await;
    assert!(appf_file::download(&ctx, "not-a-url", None, &out, true).await.is_err());
}

#[tokio::test]
async fn missing_file_download_fails_and_writes_nothing() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path_includes("/v1/blob/");
            then.status(404);
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("o");
    let ctx = ctx(&server).await;
    assert!(appf_file::download(&ctx, PAGE, Some(FID), &out, false).await.is_err());
    assert!(!out.exists());
}

#[tokio::test]
async fn rm_needs_yes_then_sends_delete() {
    let server = MockServer::start_async().await;
    let del = server
        .mock_async(|when, then| {
            when.method(DELETE)
                .path(format!("/api/file_storage/{WS}/v1/blob/{PAGE}/{FID_ENC}"));
            then.status(200).json_body(json!({"code": 0, "message": "ok"}));
        })
        .await;
    let ctx = ctx(&server).await;
    assert!(appf_file::rm(&ctx, PAGE, FID, false).await.is_err());
    assert_eq!(del.calls_async().await, 0);
    appf_file::rm(&ctx, PAGE, FID, true).await.unwrap();
    del.assert_async().await;
}

#[tokio::test]
async fn info_and_usage_read_the_routes() {
    let server = MockServer::start_async().await;
    let meta = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/file_storage/{WS}/v1/metadata/{PAGE}/{FID_ENC}"));
            then.status(200).json_body(ok(
                json!({"file_id": "x", "file_type": "text/plain", "file_size": 12, "modified_at": "t"}),
            ));
        })
        .await;
    let usage = server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/file_storage/{WS}/usage"));
            then.status(200)
                .json_body(ok(json!({"consumed_capacity": 5, "accounting_state": "disabled"})));
        })
        .await;
    let ctx = ctx(&server).await;
    appf_file::info(&ctx, PAGE, FID).await.unwrap();
    appf_file::usage(&ctx).await.unwrap();
    meta.assert_async().await;
    usage.assert_async().await;
}
