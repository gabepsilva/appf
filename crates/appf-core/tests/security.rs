use appf_core::client::{check_base_url, check_upload_url, path_segment, same_server};
use appf_core::{AppFlowyClient, Ctx, Method};
use httpmock::prelude::*;
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

const WS: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const PAGE: &str = "11111111-2222-4333-8444-555555555555";
const MEBIBYTE: usize = 1024 * 1024;

fn tokens(access: &str, refresh: &str) -> serde_json::Value {
    json!({"access_token": access, "refresh_token": refresh, "expires_in": 3600})
}

async fn serve_one_answer(head: String, mebibytes_of_body: usize, chunked: bool) -> String {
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
        if stream.write_all(head.as_bytes()).await.is_err() {
            return;
        }
        let piece = vec![b' '; MEBIBYTE];
        for _ in 0..mebibytes_of_body {
            if chunked
                && stream
                    .write_all(format!("{MEBIBYTE:x}\r\n").as_bytes())
                    .await
                    .is_err()
            {
                return;
            }
            if stream.write_all(&piece).await.is_err() {
                return;
            }
            if chunked && stream.write_all(b"\r\n").await.is_err() {
                return;
            }
        }
        if chunked {
            let _ = stream.write_all(b"0\r\n\r\n").await;
        }
        let _ = stream.shutdown().await;
    });
    format!("http://{address}")
}

#[tokio::test]
async fn password_grant_carries_no_bearer_header() {
    let server = MockServer::start_async().await;
    let without_bearer = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/token")
                .query_param("grant_type", "password")
                .header_missing("authorization")
                .json_body(json!({"email": "user@example.com", "password": "MADE-UP-PASSWORD"}));
            then.status(200)
                .json_body(tokens("NEW-ACCESS", "NEW-REFRESH"));
        })
        .await;
    let with_bearer = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/token")
                .header_exists("authorization");
            then.status(500);
        })
        .await;
    let client = AppFlowyClient::new(
        Some("user@example.com".into()),
        Some("MADE-UP-PASSWORD".into()),
        server.base_url(),
    );
    client.set_access_token(Some("OLD-ACCESS".into())).await;

    client.login().await.expect("login succeeds");

    assert_eq!(without_bearer.calls_async().await, 1);
    assert_eq!(with_bearer.calls_async().await, 0);
    assert_eq!(client.access_token().await.as_deref(), Some("NEW-ACCESS"));
}

#[tokio::test]
async fn refresh_grant_carries_no_bearer_header() {
    let server = MockServer::start_async().await;
    let without_bearer = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/token")
                .query_param("grant_type", "refresh_token")
                .header_missing("authorization")
                .json_body(json!({"refresh_token": "OLD-REFRESH"}));
            then.status(200)
                .json_body(tokens("NEW-ACCESS", "NEW-REFRESH"));
        })
        .await;
    let with_bearer = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/token")
                .header_exists("authorization");
            then.status(500);
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("OLD-ACCESS".into())).await;
    client.set_refresh_token(Some("OLD-REFRESH".into())).await;

    client.refresh_token().await.expect("refresh succeeds");

    assert_eq!(without_bearer.calls_async().await, 1);
    assert_eq!(with_bearer.calls_async().await, 0);
}

#[tokio::test]
async fn other_calls_still_carry_the_bearer_header() {
    let server = MockServer::start_async().await;
    let with_bearer = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/workspace")
                .header("authorization", "Bearer MADE-UP-ACCESS");
            then.status(200).json_body(json!({"code": 0, "data": []}));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;

    client
        .request(Method::GET, "/api/workspace", None, None)
        .await
        .expect("the call succeeds");

    with_bearer.assert_async().await;
}

#[tokio::test]
async fn redirect_on_login_is_not_followed_so_the_password_stays_at_the_first_host() {
    let other = MockServer::start_async().await;
    let other_calls = other
        .mock_async(|when, then| {
            when.any_request();
            then.status(200)
                .json_body(tokens("OTHER-ACCESS", "OTHER-REFRESH"));
        })
        .await;
    let first = MockServer::start_async().await;
    let target = format!("{}/gotrue/token?grant_type=password", other.base_url());
    first
        .mock_async(|when, then| {
            when.method(POST).path("/gotrue/token");
            then.status(307).header("location", &target);
        })
        .await;
    let client = AppFlowyClient::new(
        Some("user@example.com".into()),
        Some("MADE-UP-PASSWORD".into()),
        first.base_url(),
    );

    let err = client.login().await.unwrap_err();

    assert!(err.to_string().contains("redirect"), "{err}");
    assert_eq!(other_calls.calls_async().await, 0);
    assert!(client.access_token().await.is_none());
}

#[tokio::test]
async fn redirect_on_a_get_is_not_followed_so_the_token_stays_at_the_first_host() {
    let other = MockServer::start_async().await;
    let other_calls = other
        .mock_async(|when, then| {
            when.any_request();
            then.status(200).json_body(json!({"code": 0, "data": []}));
        })
        .await;
    let first = MockServer::start_async().await;
    let target = format!("{}/api/workspace", other.base_url());
    for status in [301u16, 302, 303, 307, 308] {
        let redirect = first
            .mock_async(|when, then| {
                when.method(GET).path("/api/workspace");
                then.status(status).header("location", &target);
            })
            .await;
        let client = AppFlowyClient::new(None, None, first.base_url());
        client.set_access_token(Some("MADE-UP-ACCESS".into())).await;

        let err = client
            .request(Method::GET, "/api/workspace", None, None)
            .await
            .unwrap_err();

        assert!(err.to_string().contains("redirect"), "{status}: {err}");
        redirect.delete_async().await;
    }
    assert_eq!(other_calls.calls_async().await, 0);
}

#[test]
fn plain_http_is_refused_for_a_host_that_is_not_loopback() {
    for address in [
        "http://appflowy.example.com",
        "http://appflowy.example.com:8080/",
        "http://192.0.2.10:8000",
        "http://0.0.0.0:8000",
        "http://[2001:db8::1]:8000",
        "http://localhost.example.com",
    ] {
        let err = check_base_url(address, false).unwrap_err();
        assert!(err.to_string().contains("--allow-http"), "{address}: {err}");
    }
}

#[test]
fn plain_http_is_accepted_for_loopback_hosts_without_the_flag() {
    for address in [
        "http://localhost",
        "http://LOCALHOST:8000",
        "http://127.0.0.1:8000",
        "http://127.8.9.10",
        "http://[::1]:8000/",
    ] {
        check_base_url(address, false).unwrap_or_else(|err| panic!("{address}: {err}"));
    }
}

#[test]
fn an_upload_address_must_be_https_unless_it_is_this_machine_and_its_signature_is_not_shown() {
    check_upload_url(
        "https://s3.example.com/bucket/key?X-Amz-Signature=secret",
        false,
    )
    .unwrap();
    check_upload_url(
        "http://localhost:8000/storage/key?X-Amz-Signature=secret",
        false,
    )
    .unwrap();
    check_upload_url(
        "http://storage.example.com/key?X-Amz-Signature=secret",
        true,
    )
    .unwrap();
    for address in [
        "http://storage.example.com/key?X-Amz-Signature=secret",
        "ftp://storage.example.com/key?X-Amz-Signature=secret",
        "not an address X-Amz-Signature=secret",
    ] {
        let refused = check_upload_url(address, false).unwrap_err().to_string();
        assert!(refused.contains("Nothing was uploaded"), "{refused}");
        assert!(!refused.contains("secret"), "{refused}");
    }
}

#[tokio::test]
async fn a_presigned_upload_sends_the_file_without_the_session() {
    let server = MockServer::start_async().await;
    let put = server.mock(|when, then| {
        when.method(PUT)
            .path("/storage/key")
            .header("content-type", "text/csv")
            .header_missing("authorization")
            .body("a,b\n");
        then.status(200);
    });
    let refused = server.mock(|when, then| {
        when.method(PUT).path("/storage/full");
        then.status(403).body("<Error>AccessDenied</Error>");
    });
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    let ctx = Ctx::for_test(client, true, Some(WS.into()));
    ctx.put_presigned(&server.url("/storage/key"), b"a,b\n", "text/csv")
        .await
        .unwrap();
    put.assert();
    let error = ctx
        .put_presigned(&server.url("/storage/full"), b"x", "text/csv")
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("403") && error.contains("AccessDenied"),
        "{error}"
    );
    refused.assert();
}

#[test]
fn allow_http_accepts_plain_http_for_any_host() {
    check_base_url("http://appflowy.example.com", true).unwrap();
}

#[test]
fn https_is_accepted_and_other_address_forms_are_refused() {
    check_base_url("https://appflowy.example.com", false).unwrap();
    for address in [
        "appflowy.example.com",
        "ftp://appflowy.example.com",
        "file:///x",
        "",
    ] {
        assert!(check_base_url(address, true).is_err(), "{address}");
    }
}

#[test]
fn same_server_compares_scheme_host_and_port_and_ignores_a_final_slash() {
    assert!(same_server(
        "https://appflowy.example.com",
        "https://appflowy.example.com/"
    ));
    assert!(same_server(
        "https://appflowy.example.com",
        "https://APPFLOWY.example.com:443"
    ));
    assert!(same_server(
        "http://127.0.0.1:8000/",
        "http://127.0.0.1:8000"
    ));
    assert!(!same_server(
        "https://appflowy.example.com",
        "http://appflowy.example.com"
    ));
    assert!(!same_server(
        "https://appflowy.example.com",
        "https://appflowy.example.com:8443"
    ));
    assert!(!same_server(
        "https://appflowy.example.com",
        "https://other.example.com"
    ));
    assert!(!same_server(
        "https://appflowy.example.com",
        "https://appflowy.example.com.other.example"
    ));
    assert!(!same_server("https://appflowy.example.com", "not a url"));
    assert!(!same_server("", ""));
}

#[tokio::test]
async fn json_answer_that_declares_more_than_the_limit_is_refused_before_it_is_read() {
    let base_url = serve_one_answer(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 68719476736\r\n\r\n"
            .to_string(),
        1,
        false,
    )
    .await;
    let client = AppFlowyClient::new(None, None, base_url);

    let err = client
        .request(Method::GET, "/api/workspace", None, None)
        .await
        .unwrap_err();

    assert!(err.to_string().contains("more than 64 MB"), "{err}");
}

#[tokio::test]
async fn endless_json_answer_is_cut_off_at_the_limit() {
    let base_url = serve_one_answer(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n"
            .to_string(),
        80,
        true,
    )
    .await;
    let client = AppFlowyClient::new(None, None, base_url);

    let err = client
        .request(Method::GET, "/api/workspace", None, None)
        .await
        .unwrap_err();

    assert!(err.to_string().contains("more than 64 MB"), "{err}");
}

#[tokio::test]
async fn raw_answer_that_declares_more_than_its_limit_is_refused() {
    let base_url = serve_one_answer(
        "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: 68719476736\r\n\r\n"
            .to_string(),
        1,
        false,
    )
    .await;
    let client = AppFlowyClient::new(None, None, base_url);

    let err = client
        .request_bytes_ext(Method::GET, "/api/health", None, None, &[])
        .await
        .err()
        .expect("the answer is refused");

    assert!(err.to_string().contains("more than 256 MB"), "{err}");
}

#[tokio::test]
async fn answer_below_the_limit_is_still_read() {
    let server = MockServer::start_async().await;
    let padding = "x".repeat(2 * MEBIBYTE);
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace");
            then.status(200)
                .json_body(json!({"code": 0, "data": {"padding": padding}}));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());

    let data = client
        .request(Method::GET, "/api/workspace", None, None)
        .await
        .expect("the answer is read");

    assert_eq!(data["padding"].as_str().map(str::len), Some(2 * MEBIBYTE));
}

#[tokio::test]
async fn download_to_streams_a_body_larger_than_the_error_envelope_limit() {
    let server = MockServer::start_async().await;
    let mut body = vec![b'{'];
    body.extend(std::iter::repeat_n(b'z', 3 * MEBIBYTE));
    let expected = body.clone();
    server
        .mock_async(|when, then| {
            when.method(GET).path("/file");
            then.status(200)
                .header("content-type", "application/json")
                .body(body);
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    let mut sink: Vec<u8> = Vec::new();

    let saved = client
        .download_to("/file", &mut sink)
        .await
        .expect("the download succeeds");

    assert_eq!(saved.bytes, expected.len() as u64);
    assert_eq!(saved.content_type.as_deref(), Some("application/json"));
    assert!(sink == expected);
}

#[tokio::test]
async fn download_to_reports_an_error_envelope_and_writes_nothing() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/file");
            then.status(200)
                .json_body(json!({"code": 1005, "message": "Record not found"}));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    let mut sink: Vec<u8> = Vec::new();

    let err = client
        .download_to("/file", &mut sink)
        .await
        .err()
        .expect("the download fails");

    assert!(err.to_string().contains("Record not found"), "{err}");
    assert!(sink.is_empty());
}

#[tokio::test]
async fn download_to_writes_a_json_file_that_is_not_an_error_envelope() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/file");
            then.status(200).body(r#"{"title": "made up"}"#);
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    let mut sink: Vec<u8> = Vec::new();

    client
        .download_to("/file", &mut sink)
        .await
        .expect("the download succeeds");

    assert_eq!(sink, br#"{"title": "made up"}"#);
}

#[test]
fn path_segment_encodes_what_would_leave_the_segment() {
    assert_eq!(path_segment(WS).unwrap(), WS);
    assert_eq!(path_segment("../../x").unwrap(), "..%2F..%2Fx");
    assert_eq!(path_segment("a?b=1#c").unwrap(), "a%3Fb%3D1%23c");
    assert_eq!(path_segment("%2e%2e").unwrap(), "%252e%252e");
    assert_eq!(path_segment("a\\b c").unwrap(), "a%5Cb%20c");
}

#[test]
fn path_segment_refuses_empty_and_dot_segments() {
    for id in ["", ".", ".."] {
        assert!(path_segment(id).is_err(), "{id:?}");
    }
}

#[tokio::test]
async fn hostile_upload_id_from_the_server_stays_inside_its_path_segment() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/file_storage/{WS}/create_upload"));
            then.status(200).json_body(
                json!({"code": 0, "data": {"upload_id": "../../../../../gotrue/admin?x=1#y"}}),
            );
        })
        .await;
    let part = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path_includes(format!("/api/file_storage/{WS}/upload_part/{PAGE}/"))
                .path_includes("/..%2F..%2F..%2F..%2F..%2Fgotrue%2Fadmin%3Fx%3D1%23y/1");
            then.status(200)
                .json_body(json!({"code": 0, "data": {"e_tag": "e1"}}));
        })
        .await;
    let complete = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/file_storage/{WS}/complete_upload"));
            then.status(200).json_body(json!({"code": 0, "data": {}}));
        })
        .await;
    let elsewhere = server
        .mock_async(|when, then| {
            when.path_includes("/gotrue/");
            then.status(200).json_body(json!({}));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;

    client
        .upload_file_multipart(WS, PAGE, b"made-up content", "text/plain")
        .await
        .expect("the upload succeeds");

    assert_eq!(part.calls_async().await, 1);
    assert_eq!(complete.calls_async().await, 1);
    assert_eq!(elsewhere.calls_async().await, 0);
}

#[tokio::test]
async fn dot_segment_upload_id_from_the_server_is_refused() {
    let server = MockServer::start_async().await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/file_storage/{WS}/create_upload"));
            then.status(200)
                .json_body(json!({"code": 0, "data": {"upload_id": ".."}}));
        })
        .await;
    let anything_else = server
        .mock_async(|when, then| {
            when.method(PUT);
            then.status(200)
                .json_body(json!({"code": 0, "data": {"e_tag": "e1"}}));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;

    let result = client
        .upload_file_multipart(WS, PAGE, b"made-up content", "text/plain")
        .await;

    assert!(result.is_err());
    assert_eq!(create.calls_async().await, 1);
    assert_eq!(anything_else.calls_async().await, 0);
}

#[tokio::test]
async fn dot_segment_ids_never_reach_the_server() {
    let server = MockServer::start_async().await;
    let any_call = server
        .mock_async(|when, then| {
            when.any_request();
            then.status(200)
                .json_body(json!({"code": 0, "data": {"file_id": "f1"}}));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;

    assert!(client.get_database_fields("..", PAGE).await.is_err());
    assert!(client.get_database_row_ids(WS, "..").await.is_err());
    assert!(client
        .upload_file_blob_v1("..", PAGE, b"x", "text/plain")
        .await
        .is_err());
    assert!(client
        .upload_file_blob_v1(WS, "..", b"x", "text/plain")
        .await
        .is_err());
    assert!(client
        .upload_file_multipart(WS, ".", b"x", "text/plain")
        .await
        .is_err());

    assert_eq!(any_call.calls_async().await, 0);
}

#[tokio::test]
async fn hostile_workspace_id_is_encoded_in_database_paths() {
    let server = MockServer::start_async().await;
    let encoded = server
        .mock_async(|when, then| {
            when.method(GET).path(format!(
                "/api/workspace/..%2F..%2Fgotrue/database/{PAGE}/fields"
            ));
            then.status(200).json_body(json!({"code": 0, "data": []}));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;

    client
        .get_database_fields("../../gotrue", PAGE)
        .await
        .expect("the call reaches the database route");

    encoded.assert_async().await;
}

#[tokio::test]
async fn view_id_from_the_server_that_would_leave_its_path_segment_is_refused() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(json!({"code": 0, "data": {
                "view_id": WS,
                "name": "Made Up",
                "children": [
                    {"view_id": "../../../gotrue/admin", "name": "Slashes", "children": []},
                    {"view_id": "..", "name": "Dots", "children": []},
                    {"view_id": "p1?x=1", "name": "Query", "children": []},
                    {"view_id": "p1", "name": "Plain", "children": []},
                    {"view_id": PAGE, "name": "Usual", "children": []}
                ]
            }}));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("MADE-UP-ACCESS".into())).await;
    let ctx = Ctx::for_test(client, false, Some(WS.into()));

    for hostile in ["Slashes", "Dots", "Query"] {
        let err = ctx.resolve_view_id(WS, hostile).await.unwrap_err();
        assert!(
            err.to_string().contains("cannot go into a request path"),
            "{err}"
        );
    }
    assert_eq!(ctx.resolve_view_id(WS, "Plain").await.unwrap(), "p1");
    assert_eq!(ctx.resolve_view_id(WS, "Usual").await.unwrap(), PAGE);
}
