use appf_core::{AppFlowyClient, Ctx};
use appf_file::{match_file_id, StoredFile};
use httpmock::prelude::*;
use httpmock::Mock;
use serde_json::{json, Value};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const PAGE: &str = "a000000a-0000-4000-8000-00000000000a";
const OTHER_PAGE: &str = "a000000b-0000-4000-8000-00000000000b";
const SHORT: &str = "abc_DEF-1=";
const SHORT_ENC: &str = "abc_DEF-1%3D";
const FULL: &str = "abc_DEF-1=.txt";
const FULL_ENC: &str = "abc_DEF-1%3D.txt";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, false, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

fn entry(page: &str, file_id: &str) -> Value {
    json!({
        "workspace_id": WS,
        "file_id": format!("{page}_{file_id}"),
        "file_type": "text/plain",
        "file_size": 5,
        "modified_at": "2026-01-02T03:04:05Z",
    })
}

fn stored(file_id: &str) -> StoredFile {
    StoredFile {
        file_id: file_id.into(),
        file_type: "text/plain".into(),
        file_size: Some(5),
        modified_at: "2026-01-02T03:04:05Z".into(),
    }
}

async fn list<'a>(server: &'a MockServer, entries: Value) -> Mock<'a> {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/file_storage/{WS}/blobs"));
            then.status(200).json_body(ok(entries));
        })
        .await
}

async fn blob<'a>(server: &'a MockServer, method: Method, file_id: &str, status: u16) -> Mock<'a> {
    let path = format!("/api/file_storage/{WS}/v1/blob/{PAGE}/{file_id}");
    server
        .mock_async(|when, then| {
            when.method(method).path(path);
            if status == 200 {
                then.status(200)
                    .header("content-type", "text/plain")
                    .body("data!");
            } else {
                then.status(status);
            }
        })
        .await
}

#[test]
fn a_file_id_without_its_ending_matches_the_one_stored_file_that_has_it() {
    let files = [stored(FULL), stored("zzz=.png")];

    assert_eq!(match_file_id(&files, SHORT).unwrap(), Some(FULL));
    assert_eq!(match_file_id(&files, FULL).unwrap(), Some(FULL));
    assert_eq!(match_file_id(&files, "zzz=").unwrap(), Some("zzz=.png"));
}

#[test]
fn a_file_id_matches_a_stored_id_that_ends_with_a_dot_only() {
    let files = [stored("abc=.")];

    assert_eq!(match_file_id(&files, "abc=").unwrap(), Some("abc=."));
}

#[test]
fn a_file_id_does_not_match_a_stored_id_that_only_starts_with_the_same_letters() {
    let files = [stored("abc_DEF-1=X.txt"), stored("abc_DEF-1")];

    assert_eq!(match_file_id(&files, SHORT).unwrap(), None);
    assert_eq!(match_file_id(&files, "abc").unwrap(), None);
    assert_eq!(match_file_id(&files, "").unwrap(), None);
}

#[test]
fn a_file_id_that_matches_two_stored_files_is_refused_and_both_are_named() {
    let files = [stored("abc_DEF-1=.txt"), stored("abc_DEF-1=.md")];

    let error = match_file_id(&files, SHORT).unwrap_err().to_string();

    assert!(error.contains("2 stored files"), "{error}");
    assert!(error.contains("abc_DEF-1=.txt"), "{error}");
    assert!(error.contains("abc_DEF-1=.md"), "{error}");
    assert!(error.contains("one of these full file ids"), "{error}");
}

#[test]
fn the_error_for_two_matching_files_keeps_each_stored_id_on_one_line() {
    let files = [stored("abc=.a\nb"), stored("abc=.\u{1b}c")];

    let error = match_file_id(&files, "abc=").unwrap_err().to_string();

    assert!(!error.contains(['\n', '\u{1b}']), "{error:?}");
}

#[test]
fn the_full_file_id_wins_when_another_stored_id_starts_with_it() {
    let files = [stored("abc="), stored("abc=.txt")];

    assert_eq!(match_file_id(&files, "abc=").unwrap(), Some("abc="));
}

#[tokio::test]
async fn download_with_a_file_id_without_its_ending_saves_the_stored_file() {
    let server = MockServer::start_async().await;
    let short = blob(&server, GET, SHORT_ENC, 404).await;
    let full = blob(&server, GET, FULL_ENC, 200).await;
    let listing = list(
        &server,
        json!([entry(PAGE, FULL), entry(OTHER_PAGE, "abc_DEF-1=.md")]),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.txt");
    let ctx = ctx(&server).await;

    appf_file::download(&ctx, PAGE, Some(SHORT), &out, false)
        .await
        .unwrap();

    assert_eq!(std::fs::read_to_string(&out).unwrap(), "data!");
    assert_eq!(short.calls_async().await, 1);
    assert_eq!(listing.calls_async().await, 1);
    assert_eq!(full.calls_async().await, 1);
}

#[tokio::test]
async fn download_with_the_full_file_id_does_not_ask_for_the_list() {
    let server = MockServer::start_async().await;
    let full = blob(&server, GET, FULL_ENC, 200).await;
    let listing = list(&server, json!([entry(PAGE, FULL)])).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.txt");
    let ctx = ctx(&server).await;

    appf_file::download(&ctx, PAGE, Some(FULL), &out, false)
        .await
        .unwrap();

    assert_eq!(full.calls_async().await, 1);
    assert_eq!(listing.calls_async().await, 0);
}

#[tokio::test]
async fn download_of_a_full_url_still_works_and_does_not_ask_for_the_list() {
    let server = MockServer::start_async().await;
    let full = blob(&server, GET, FULL_ENC, 200).await;
    let listing = list(&server, json!([entry(PAGE, FULL)])).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.txt");
    let url = format!(
        "{}/api/file_storage/{WS}/v1/blob/{PAGE}/{FULL_ENC}",
        server.base_url()
    );
    let ctx = ctx(&server).await;

    appf_file::download(&ctx, &url, None, &out, false)
        .await
        .unwrap();

    assert_eq!(std::fs::read_to_string(&out).unwrap(), "data!");
    assert_eq!(full.calls_async().await, 1);
    assert_eq!(listing.calls_async().await, 0);
}

#[tokio::test]
async fn download_of_a_full_url_with_a_short_id_fails_as_before_without_a_guess() {
    let server = MockServer::start_async().await;
    blob(&server, GET, SHORT_ENC, 404).await;
    let full = blob(&server, GET, FULL_ENC, 200).await;
    let listing = list(&server, json!([entry(PAGE, FULL)])).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.txt");
    let url = format!(
        "{}/api/file_storage/{WS}/v1/blob/{PAGE}/{SHORT_ENC}",
        server.base_url()
    );
    let ctx = ctx(&server).await;

    let error = appf_file::download(&ctx, &url, None, &out, false)
        .await
        .unwrap_err();

    assert_eq!(error.status(), Some(404), "{error}");
    assert!(!out.exists());
    assert_eq!(full.calls_async().await, 0);
    assert_eq!(listing.calls_async().await, 0);
}

#[tokio::test]
async fn download_with_a_file_id_that_matches_two_files_is_refused_and_writes_nothing() {
    let server = MockServer::start_async().await;
    blob(&server, GET, SHORT_ENC, 404).await;
    let txt = blob(&server, GET, FULL_ENC, 200).await;
    let md = blob(&server, GET, "abc_DEF-1%3D.md", 200).await;
    list(
        &server,
        json!([entry(PAGE, FULL), entry(PAGE, "abc_DEF-1=.md")]),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.txt");
    let ctx = ctx(&server).await;

    let error = appf_file::download(&ctx, PAGE, Some(SHORT), &out, false)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("2 stored files"), "{error}");
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    assert_eq!(txt.calls_async().await + md.calls_async().await, 0);
}

#[tokio::test]
async fn download_with_a_file_id_no_stored_file_matches_gives_the_first_answer_of_the_server() {
    let server = MockServer::start_async().await;
    blob(&server, GET, SHORT_ENC, 404).await;
    list(
        &server,
        json!([entry(OTHER_PAGE, FULL), entry(PAGE, "other=.txt")]),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.txt");
    let ctx = ctx(&server).await;

    let error = appf_file::download(&ctx, PAGE, Some(SHORT), &out, false)
        .await
        .unwrap_err();

    assert_eq!(error.status(), Some(404), "{error}");
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn download_with_a_short_id_gives_the_first_answer_when_the_list_is_not_served() {
    let server = MockServer::start_async().await;
    blob(&server, GET, SHORT_ENC, 404).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.txt");
    let ctx = ctx(&server).await;

    let error = appf_file::download(&ctx, PAGE, Some(SHORT), &out, false)
        .await
        .unwrap_err();

    assert_eq!(error.status(), Some(404), "{error}");
    assert!(!out.exists());
}

#[tokio::test]
async fn info_with_a_file_id_without_its_ending_reads_the_stored_file() {
    let server = MockServer::start_async().await;
    let short = server
        .mock_async(|when, then| {
            when.method(GET).path(format!(
                "/api/file_storage/{WS}/v1/metadata/{PAGE}/{SHORT_ENC}"
            ));
            then.status(200)
                .json_body(json!({"code": -2, "message": "Record not found"}));
        })
        .await;
    let full = server
        .mock_async(|when, then| {
            when.method(GET).path(format!(
                "/api/file_storage/{WS}/v1/metadata/{PAGE}/{FULL_ENC}"
            ));
            then.status(200).json_body(ok(json!({
                "file_id": format!("{PAGE}_{FULL}"),
                "file_type": "text/plain",
                "file_size": 5,
                "modified_at": "t",
            })));
        })
        .await;
    list(&server, json!([entry(PAGE, FULL)])).await;
    let ctx = ctx(&server).await;

    appf_file::info(&ctx, PAGE, SHORT).await.unwrap();

    assert_eq!(short.calls_async().await, 1);
    assert_eq!(full.calls_async().await, 1);
}

#[tokio::test]
async fn rm_with_a_file_id_without_its_ending_deletes_the_stored_file_only() {
    let server = MockServer::start_async().await;
    let short = blob(&server, DELETE, SHORT_ENC, 200).await;
    let full = server
        .mock_async(|when, then| {
            when.method(DELETE)
                .path(format!("/api/file_storage/{WS}/v1/blob/{PAGE}/{FULL_ENC}"));
            then.status(200)
                .json_body(json!({"code": 0, "message": "ok"}));
        })
        .await;
    list(
        &server,
        json!([entry(PAGE, FULL), entry(OTHER_PAGE, "abc_DEF-1=.md")]),
    )
    .await;
    let ctx = ctx(&server).await;

    appf_file::rm(&ctx, PAGE, SHORT, true).await.unwrap();

    assert_eq!(full.calls_async().await, 1);
    assert_eq!(short.calls_async().await, 0);
}

#[tokio::test]
async fn rm_of_a_file_the_page_does_not_hold_is_refused_and_sends_no_delete() {
    let server = MockServer::start_async().await;
    let deletes = server
        .mock_async(|when, then| {
            when.method(DELETE);
            then.status(200)
                .json_body(json!({"code": 0, "message": "ok"}));
        })
        .await;
    list(
        &server,
        json!([entry(OTHER_PAGE, FULL), entry(PAGE, "other=.txt")]),
    )
    .await;
    let ctx = ctx(&server).await;

    let error = appf_file::rm(&ctx, PAGE, SHORT, true)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("Nothing was deleted"), "{error}");
    assert_eq!(deletes.calls_async().await, 0);
}

#[tokio::test]
async fn rm_with_a_file_id_that_matches_two_files_is_refused_and_sends_no_delete() {
    let server = MockServer::start_async().await;
    let deletes = server
        .mock_async(|when, then| {
            when.method(DELETE);
            then.status(200)
                .json_body(json!({"code": 0, "message": "ok"}));
        })
        .await;
    list(
        &server,
        json!([entry(PAGE, FULL), entry(PAGE, "abc_DEF-1=.md")]),
    )
    .await;
    let ctx = ctx(&server).await;

    let error = appf_file::rm(&ctx, PAGE, SHORT, true)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("2 stored files"), "{error}");
    assert_eq!(deletes.calls_async().await, 0);
}

#[tokio::test]
async fn rm_without_yes_asks_for_nothing_from_the_server() {
    let server = MockServer::start_async().await;
    let requests = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(200).json_body(ok(json!([])));
        })
        .await;
    let ctx = ctx(&server).await;

    assert!(appf_file::rm(&ctx, PAGE, SHORT, false).await.is_err());

    assert_eq!(requests.calls_async().await, 0);
}

#[tokio::test]
async fn ls_reads_the_list_of_the_workspace_once() {
    let server = MockServer::start_async().await;
    let listing = list(
        &server,
        json!([entry(PAGE, FULL), entry(OTHER_PAGE, "zzz=.png"), {"file_id": 7}, "text"]),
    )
    .await;
    let ctx = ctx(&server).await;

    appf_file::ls(&ctx, PAGE).await.unwrap();

    assert_eq!(listing.calls_async().await, 1);
}

#[tokio::test]
async fn ls_fails_in_plain_words_when_the_server_sends_no_list() {
    let server = MockServer::start_async().await;
    list(&server, json!({"files": "none"})).await;
    let ctx = ctx(&server).await;

    let error = appf_file::ls(&ctx, PAGE).await.unwrap_err().to_string();

    assert!(error.contains("no list of stored files"), "{error}");
}

#[tokio::test]
async fn url_with_a_file_id_without_its_ending_asks_for_the_list() {
    let server = MockServer::start_async().await;
    let listing = list(&server, json!([entry(PAGE, FULL)])).await;
    let ctx = ctx(&server).await;

    appf_file::url(&ctx, PAGE, SHORT).await.unwrap();

    assert_eq!(listing.calls_async().await, 1);
}

#[tokio::test]
async fn upload_refuses_a_directory_and_sends_nothing() {
    let server = MockServer::start_async().await;
    let requests = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(200).json_body(ok(json!({"file_id": "f"})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(&server).await;

    let error = appf_file::upload(&ctx, dir.path(), PAGE, None)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("Cannot read the local file"), "{error}");
    assert!(error.contains("not a regular file"), "{error}");
    assert_eq!(requests.calls_async().await, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn upload_refuses_a_named_pipe_at_once_and_sends_nothing() {
    let server = MockServer::start_async().await;
    let requests = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(200).json_body(ok(json!({"file_id": "f"})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let pipe = dir.path().join("pipe.txt");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap();
    assert!(made.success());
    let ctx = ctx(&server).await;

    let upload = appf_file::upload(&ctx, &pipe, PAGE, None);
    let error = tokio::time::timeout(std::time::Duration::from_secs(10), upload)
        .await
        .expect("the upload must not wait for a writer on the pipe")
        .unwrap_err()
        .to_string();

    assert!(error.contains("not a regular file"), "{error}");
    assert_eq!(requests.calls_async().await, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn upload_still_follows_a_symbolic_link_the_user_named() {
    let server = MockServer::start_async().await;
    let put = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/file_storage/{WS}/v1/blob/{PAGE}"))
                .body("linked text");
            then.status(200)
                .json_body(ok(json!({"file_id": "f1=.txt"})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.txt");
    std::fs::write(&real, "linked text").unwrap();
    let link = dir.path().join("link.txt");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let ctx = ctx(&server).await;

    appf_file::upload(&ctx, &link, PAGE, None).await.unwrap();

    assert_eq!(put.calls_async().await, 1);
}

#[tokio::test]
async fn upload_fails_when_the_server_names_the_file_with_two_dots() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/file_storage/{WS}/v1/blob/{PAGE}"));
            then.status(200).json_body(ok(json!({"file_id": ".."})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "text").unwrap();
    let ctx = ctx(&server).await;

    let error = appf_file::upload(&ctx, &file, PAGE, None)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("cannot go into a URL"), "{error}");
}
