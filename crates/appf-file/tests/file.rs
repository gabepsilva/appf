use appf_core::client::MULTIPART_CHUNK_SIZE_BYTES;
use appf_core::{AppFlowyClient, Ctx};
use httpmock::prelude::*;
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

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

fn file_names(folder: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

async fn serve_a_download_that_breaks_off(declared: usize, sent: usize) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0u8; 4096];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            match stream.read(&mut buffer).await {
                Ok(0) | Err(_) => return,
                Ok(read) => request.extend_from_slice(&buffer[..read]),
            }
        }
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: {declared}\r\n\r\n"
        );
        if stream.write_all(head.as_bytes()).await.is_err() {
            return;
        }
        let _ = stream.write_all(&vec![7u8; sent]).await;
        let _ = stream.shutdown().await;
    });
    format!("http://{address}")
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
            when.method(POST)
                .path(format!("/api/file_storage/{WS}/create_upload"));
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
            when.method(PUT)
                .path(format!("/api/file_storage/{WS}/complete_upload"));
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.bin");
    std::fs::write(&file, vec![7u8; MULTIPART_CHUNK_SIZE_BYTES + 10]).unwrap();
    let ctx = ctx(&server).await;
    appf_file::upload(&ctx, &file, PAGE, Some("application/x-test"))
        .await
        .unwrap();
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
            then.status(200)
                .header("content-type", "text/plain")
                .body("data!");
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.txt");
    let ctx = ctx(&server).await;
    appf_file::download(&ctx, PAGE, Some(FID), &out, false)
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "data!");
    let err = appf_file::download(&ctx, PAGE, Some(FID), &out, false)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("--force"));
    appf_file::download(&ctx, PAGE, Some(FID), &out, true)
        .await
        .unwrap();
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
    appf_file::download(&ctx, &url, None, &out, false)
        .await
        .unwrap();
    get.assert_async().await;
    assert!(appf_file::download(&ctx, "not-a-url", None, &out, true)
        .await
        .is_err());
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
    assert!(appf_file::download(&ctx, PAGE, Some(FID), &out, false)
        .await
        .is_err());
    assert!(!out.exists());
}

#[tokio::test]
async fn rm_needs_yes_then_sends_delete() {
    let server = MockServer::start_async().await;
    let del = server
        .mock_async(|when, then| {
            when.method(DELETE)
                .path(format!("/api/file_storage/{WS}/v1/blob/{PAGE}/{FID_ENC}"));
            then.status(200)
                .json_body(json!({"code": 0, "message": "ok"}));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/file_storage/{WS}/blobs"));
            then.status(200)
                .json_body(ok(json!([{"file_id": format!("{PAGE}_{FID}")}])));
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
            when.method(GET)
                .path(format!("/api/file_storage/{WS}/usage"));
            then.status(200).json_body(ok(
                json!({"consumed_capacity": 5, "accounting_state": "disabled"}),
            ));
        })
        .await;
    let ctx = ctx(&server).await;
    appf_file::info(&ctx, PAGE, FID).await.unwrap();
    appf_file::usage(&ctx).await.unwrap();
    meta.assert_async().await;
    usage.assert_async().await;
}

#[tokio::test]
async fn download_that_breaks_off_leaves_no_half_file_and_no_temporary_file() {
    let base_url = serve_a_download_that_breaks_off(4 * 1024 * 1024, 2 * 1024 * 1024).await;
    let client = AppFlowyClient::new(None, None, base_url);
    client.set_access_token(Some("t".into())).await;
    let ctx = Ctx::for_test(client, false, Some(WS.into()));
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.bin");

    let result = appf_file::download(&ctx, PAGE, Some(FID), &out, false).await;

    assert!(result.is_err());
    assert!(
        file_names(dir.path()).is_empty(),
        "{:?}",
        file_names(dir.path())
    );
}

#[tokio::test]
async fn forced_download_that_breaks_off_keeps_the_file_that_was_there() {
    let base_url = serve_a_download_that_breaks_off(4 * 1024 * 1024, 2 * 1024 * 1024).await;
    let client = AppFlowyClient::new(None, None, base_url);
    client.set_access_token(Some("t".into())).await;
    let ctx = Ctx::for_test(client, false, Some(WS.into()));
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.bin");
    std::fs::write(&out, "earlier").unwrap();

    let result = appf_file::download(&ctx, PAGE, Some(FID), &out, true).await;

    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "earlier");
    assert_eq!(file_names(dir.path()), ["out.bin"]);
}

#[tokio::test]
async fn error_answer_to_a_forced_download_keeps_the_file_that_was_there() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path_includes("/v1/blob/");
            then.status(200)
                .json_body(json!({"code": 1012, "message": "Made-up refusal"}));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.bin");
    std::fs::write(&out, "earlier").unwrap();
    let ctx = ctx(&server).await;

    let err = appf_file::download(&ctx, PAGE, Some(FID), &out, true)
        .await
        .unwrap_err();

    assert!(err.to_string().contains("Made-up refusal"), "{err}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "earlier");
    assert_eq!(file_names(dir.path()), ["out.bin"]);
}

#[tokio::test]
async fn large_download_arrives_complete_and_leaves_no_temporary_file() {
    let server = MockServer::start_async().await;
    let body: Vec<u8> = (0..3 * 1024 * 1024usize)
        .map(|index| (index % 251) as u8)
        .collect();
    let served = body.clone();
    server
        .mock_async(move |when, then| {
            when.method(GET).path_includes("/v1/blob/");
            then.status(200)
                .header("content-type", "application/octet-stream")
                .body(served);
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.bin");
    let ctx = ctx(&server).await;

    appf_file::download(&ctx, PAGE, Some(FID), &out, false)
        .await
        .unwrap();

    assert!(std::fs::read(&out).unwrap() == body);
    assert_eq!(file_names(dir.path()), ["out.bin"]);
}

#[tokio::test]
async fn download_from_a_url_whose_ids_are_dot_segments_is_refused_before_any_call() {
    let server = MockServer::start_async().await;
    let calls = server
        .mock_async(|when, then| {
            when.any_request();
            then.status(200).body("x");
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.bin");
    let ctx = ctx(&server).await;

    for tail in [
        format!("../v1/blob/{PAGE}/f1"),
        format!("%2e%2e/v1/blob/{PAGE}/f1"),
        format!("{WS}/v1/blob/../f1"),
        format!("{WS}/v1/blob/{PAGE}/%2E%2E"),
        format!("{WS}/v1/blob/{PAGE}/."),
    ] {
        let url = format!("{}/api/file_storage/{tail}", server.base_url());

        let result = appf_file::download(&ctx, &url, None, &out, false).await;

        assert!(result.is_err(), "{tail}");
    }
    assert_eq!(calls.calls_async().await, 0);
    assert!(file_names(dir.path()).is_empty());
}

#[tokio::test]
async fn hostile_ids_in_a_url_stay_inside_their_path_segments() {
    let server = MockServer::start_async().await;
    let encoded = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/file_storage/..%2F..%2Fgotrue/v1/blob/d%2F..%2Fe/f%3Fx%3D1%23y");
            then.status(200).body("x");
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.bin");
    let url = format!(
        "{}/api/file_storage/..%2F..%2Fgotrue/v1/blob/d%2F..%2Fe/f%3Fx%3D1%23y",
        server.base_url()
    );
    let ctx = ctx(&server).await;

    appf_file::download(&ctx, &url, None, &out, false)
        .await
        .unwrap();

    encoded.assert_async().await;
}

#[tokio::test]
async fn hostile_file_id_is_encoded_for_info_and_rm() {
    let server = MockServer::start_async().await;
    let meta = server
        .mock_async(|when, then| {
            when.method(GET).path(format!(
                "/api/file_storage/{WS}/v1/metadata/{PAGE}/..%2F..%2Fusage"
            ));
            then.status(200).json_body(ok(json!({"file_id": "x"})));
        })
        .await;
    let del = server
        .mock_async(|when, then| {
            when.method(DELETE).path(format!(
                "/api/file_storage/{WS}/v1/blob/{PAGE}/..%2F..%2Fusage"
            ));
            then.status(200)
                .json_body(json!({"code": 0, "message": "ok"}));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/file_storage/{WS}/blobs"));
            then.status(200)
                .json_body(ok(json!([{"file_id": format!("{PAGE}_../../usage")}])));
        })
        .await;
    let ctx = ctx(&server).await;

    appf_file::info(&ctx, PAGE, "../../usage").await.unwrap();
    appf_file::rm(&ctx, PAGE, "../../usage", true)
        .await
        .unwrap();
    assert!(appf_file::rm(&ctx, PAGE, "..", true).await.is_err());

    meta.assert_async().await;
    del.assert_async().await;
}

#[tokio::test]
async fn rm_deletes_nothing_when_the_files_of_the_page_cannot_be_listed() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/file_storage/{WS}/blobs"));
            then.status(404)
                .json_body(json!({"code": 1, "message": "no list"}));
        })
        .await;
    let del = server
        .mock_async(|when, then| {
            when.method(DELETE);
            then.status(200)
                .json_body(json!({"code": 0, "message": "ok"}));
        })
        .await;
    let ctx = ctx(&server).await;

    let error = appf_file::rm(&ctx, PAGE, "abc=.pdf", true)
        .await
        .unwrap_err();

    assert!(
        error.to_string().starts_with("Nothing was deleted"),
        "{error}"
    );
    assert_eq!(del.calls_async().await, 0);
}
