#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use httpmock::prelude::*;
use serde_json::{json, Value};

const SAVED_ACCESS: &str = "MADE-UP-ACCESS";
const SAVED_REFRESH: &str = "MADE-UP-REFRESH";
const PASSWORD: &str = "MADE-UP-PASSWORD";
const LOGIN_ENV: [(&str, &str); 2] = [
    ("APPFLOWY_EMAIL", "user@example.com"),
    ("APPFLOWY_PASSWORD", PASSWORD),
];

fn binary() -> PathBuf {
    match std::env::var_os("APPF_BIN") {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(env!("CARGO_BIN_EXE_appf")),
    }
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "", "data": data})
}

fn tokens(access: &str, refresh: &str) -> Value {
    json!({"access_token": access, "refresh_token": refresh, "expires_in": 3600})
}

struct Run {
    success: bool,
    stdout: String,
    stderr: String,
}

async fn appf(cfg: &Path, envs: &[(&str, &str)], args: &[&str], stdin: Option<&str>) -> Run {
    let mut command = tokio::process::Command::new(binary());
    command
        .env_clear()
        .env("APPF_CONFIG_DIR", cfg)
        .env(
            "HOME",
            cfg.parent().expect("the configuration folder has a parent"),
        )
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (name, value) in envs {
        command.env(name, value);
    }
    let mut child = command.spawn().expect("the appf binary starts");
    if let Some(text) = stdin {
        use tokio::io::AsyncWriteExt as _;
        let mut pipe = child.stdin.take().expect("standard input is piped");
        pipe.write_all(text.as_bytes())
            .await
            .expect("standard input accepts the text");
    }
    let output = tokio::time::timeout(Duration::from_secs(90), child.wait_with_output())
        .await
        .expect("appf ends in time")
        .expect("appf can be waited for");
    Run {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn credentials_file(cfg: &Path) -> PathBuf {
    cfg.join("credentials.json")
}

fn write_credentials(cfg: &Path, base_url: &str, mode: u32) {
    std::fs::create_dir_all(cfg).unwrap();
    let path = credentials_file(cfg);
    std::fs::write(
        &path,
        json!({
            "email": "user@example.com",
            "base_url": base_url,
            "access_token": SAVED_ACCESS,
            "refresh_token": SAVED_REFRESH,
        })
        .to_string(),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn saved(cfg: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(credentials_file(cfg)).unwrap()).unwrap()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn file_names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

async fn any_call(server: &MockServer) -> httpmock::Mock<'_> {
    server
        .mock_async(|when, then| {
            when.any_request();
            then.status(200).json_body(ok(json!([])));
        })
        .await
}

async fn login_route(server: &MockServer) -> httpmock::Mock<'_> {
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/token")
                .query_param("grant_type", "password")
                .json_body(json!({"email": "user@example.com", "password": PASSWORD}));
            then.status(200)
                .json_body(tokens("NEW-ACCESS", "NEW-REFRESH"));
        })
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_session_is_not_sent_to_a_server_named_by_the_base_url_flag() {
    let home = MockServer::start_async().await;
    let home_calls = any_call(&home).await;
    let other = MockServer::start_async().await;
    let other_calls = any_call(&other).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &home.base_url(), 0o600);
    let before = std::fs::read_to_string(credentials_file(&cfg)).unwrap();

    let run = appf(
        &cfg,
        &[],
        &["--base-url", &other.base_url(), "workspaces"],
        None,
    )
    .await;

    assert!(!run.success, "{}", run.stdout);
    assert!(run.stderr.contains("Not signed in at"), "{}", run.stderr);
    assert!(
        run.stderr
            .contains(&format!("appf --base-url {} login", other.base_url())),
        "{}",
        run.stderr
    );
    assert_eq!(other_calls.calls_async().await, 0);
    assert_eq!(home_calls.calls_async().await, 0);
    assert_eq!(
        std::fs::read_to_string(credentials_file(&cfg)).unwrap(),
        before
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_session_is_not_sent_to_a_server_named_by_the_environment() {
    let home = MockServer::start_async().await;
    let other = MockServer::start_async().await;
    let other_calls = any_call(&other).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &home.base_url(), 0o600);
    let before = std::fs::read_to_string(credentials_file(&cfg)).unwrap();

    let run = appf(
        &cfg,
        &[("APPFLOWY_BASE_URL", &other.base_url())],
        &["workspaces"],
        None,
    )
    .await;

    assert!(!run.success, "{}", run.stdout);
    assert!(run.stderr.contains("Not signed in at"), "{}", run.stderr);
    assert_eq!(other_calls.calls_async().await, 0);
    assert_eq!(
        std::fs::read_to_string(credentials_file(&cfg)).unwrap(),
        before
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_session_is_used_at_its_own_server_when_the_flag_adds_a_final_slash() {
    let home = MockServer::start_async().await;
    let with_bearer = home
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/workspace")
                .header("authorization", format!("Bearer {SAVED_ACCESS}"));
            then.status(200).json_body(ok(json!([])));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &home.base_url(), 0o600);

    let address = format!("{}/", home.base_url());
    let run = appf(&cfg, &[], &["--base-url", &address, "workspaces"], None).await;

    assert!(run.success, "{}", run.stderr);
    assert_eq!(with_bearer.calls_async().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_on_401_at_the_same_server_saves_the_new_tokens_with_mode_600() {
    let home = MockServer::start_async().await;
    let expired = home
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/workspace")
                .header("authorization", format!("Bearer {SAVED_ACCESS}"));
            then.status(401)
                .json_body(json!({"code": 1024, "message": "expired"}));
        })
        .await;
    let refresh_without_bearer = home
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/token")
                .query_param("grant_type", "refresh_token")
                .header_missing("authorization")
                .json_body(json!({"refresh_token": SAVED_REFRESH}));
            then.status(200)
                .json_body(tokens("NEW-ACCESS", "NEW-REFRESH"));
        })
        .await;
    let refresh_with_bearer = home
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/token")
                .header_exists("authorization");
            then.status(500);
        })
        .await;
    let renewed = home
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/workspace")
                .header("authorization", "Bearer NEW-ACCESS");
            then.status(200).json_body(ok(json!([])));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &home.base_url(), 0o600);

    let run = appf(&cfg, &[], &["workspaces"], None).await;

    assert!(run.success, "{}", run.stderr);
    assert_eq!(expired.calls_async().await, 1);
    assert_eq!(refresh_without_bearer.calls_async().await, 1);
    assert_eq!(refresh_with_bearer.calls_async().await, 0);
    assert_eq!(renewed.calls_async().await, 1);
    let saved = saved(&cfg);
    assert_eq!(saved["access_token"], "NEW-ACCESS");
    assert_eq!(saved["refresh_token"], "NEW-REFRESH");
    assert_eq!(saved["base_url"], home.base_url());
    assert_eq!(mode(&credentials_file(&cfg)), 0o600);
    assert_eq!(file_names(&cfg), ["credentials.json"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn login_at_another_server_takes_the_password_from_standard_input_and_replaces_the_saved_session(
) {
    let home = MockServer::start_async().await;
    let home_calls = any_call(&home).await;
    let other = MockServer::start_async().await;
    let login_with_bearer = other
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/token")
                .header_exists("authorization");
            then.status(500);
        })
        .await;
    let login = login_route(&other).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &home.base_url(), 0o600);

    let run = appf(
        &cfg,
        &[],
        &[
            "--base-url",
            &other.base_url(),
            "login",
            "--email",
            "user@example.com",
        ],
        Some("MADE-UP-PASSWORD\n"),
    )
    .await;

    assert!(run.success, "{}", run.stderr);
    assert_eq!(login.calls_async().await, 1);
    assert_eq!(login_with_bearer.calls_async().await, 0);
    assert_eq!(home_calls.calls_async().await, 0);
    let saved = saved(&cfg);
    assert_eq!(saved["access_token"], "NEW-ACCESS");
    assert_eq!(saved["refresh_token"], "NEW-REFRESH");
    assert_eq!(saved["base_url"], other.base_url());
    assert_eq!(mode(&credentials_file(&cfg)), 0o600);
    assert!(!std::fs::read_to_string(credentials_file(&cfg))
        .unwrap()
        .contains(PASSWORD));
}

#[tokio::test(flavor = "multi_thread")]
async fn login_has_no_password_flag() {
    let server = MockServer::start_async().await;
    let calls = any_call(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");

    let run = appf(
        &cfg,
        &[],
        &[
            "--base-url",
            &server.base_url(),
            "login",
            "--email",
            "user@example.com",
            "--password",
            PASSWORD,
        ],
        None,
    )
    .await;

    assert!(!run.success, "{}", run.stdout);
    assert!(run.stderr.contains("--password"), "{}", run.stderr);
    assert_eq!(calls.calls_async().await, 0);
    assert!(!credentials_file(&cfg).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn logout_at_the_saved_server_ends_the_session_and_deletes_the_file() {
    let home = MockServer::start_async().await;
    let ended = home
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/logout")
                .header("authorization", format!("Bearer {SAVED_ACCESS}"));
            then.status(204);
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &home.base_url(), 0o600);

    let run = appf(&cfg, &[], &["logout"], None).await;

    assert!(run.success, "{}", run.stderr);
    assert!(
        run.stdout.contains("Session on the server: ended"),
        "{}",
        run.stdout
    );
    assert_eq!(ended.calls_async().await, 1);
    assert!(!credentials_file(&cfg).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn logout_that_renews_the_tokens_on_the_way_still_deletes_the_file() {
    let home = MockServer::start_async().await;
    home.mock_async(|when, then| {
        when.method(POST)
            .path("/gotrue/logout")
            .header("authorization", format!("Bearer {SAVED_ACCESS}"));
        then.status(401)
            .json_body(json!({"code": 1024, "message": "expired"}));
    })
    .await;
    home.mock_async(|when, then| {
        when.method(POST)
            .path("/gotrue/token")
            .query_param("grant_type", "refresh_token");
        then.status(200)
            .json_body(tokens("NEW-ACCESS", "NEW-REFRESH"));
    })
    .await;
    let ended = home
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/logout")
                .header("authorization", "Bearer NEW-ACCESS");
            then.status(204);
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &home.base_url(), 0o600);

    let run = appf(&cfg, &[], &["logout"], None).await;

    assert!(run.success, "{}", run.stderr);
    assert_eq!(ended.calls_async().await, 1);
    assert!(file_names(&cfg).is_empty(), "{:?}", file_names(&cfg));
}

#[tokio::test(flavor = "multi_thread")]
async fn logout_under_another_base_url_ends_the_saved_session_at_its_own_server_only() {
    let home = MockServer::start_async().await;
    let ended = home
        .mock_async(|when, then| {
            when.method(POST)
                .path("/gotrue/logout")
                .header("authorization", format!("Bearer {SAVED_ACCESS}"));
            then.status(204);
        })
        .await;
    let other = MockServer::start_async().await;
    let other_calls = any_call(&other).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &home.base_url(), 0o600);

    let run = appf(
        &cfg,
        &[("APPFLOWY_BASE_URL", &other.base_url())],
        &["logout"],
        None,
    )
    .await;

    assert!(run.success, "{}", run.stderr);
    assert!(
        run.stdout.contains("Session on the server: ended"),
        "{}",
        run.stdout
    );
    assert_eq!(ended.calls_async().await, 1);
    assert_eq!(other_calls.calls_async().await, 0);
    assert!(!credentials_file(&cfg).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn login_does_not_follow_a_307_to_another_host() {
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
    let redirected = first
        .mock_async(|when, then| {
            when.method(POST).path("/gotrue/token");
            then.status(307).header("location", &target);
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");

    let run = appf(
        &cfg,
        &LOGIN_ENV,
        &["--base-url", &first.base_url(), "login"],
        None,
    )
    .await;

    assert!(!run.success, "{}", run.stdout);
    assert!(run.stderr.contains("redirect"), "{}", run.stderr);
    assert_eq!(redirected.calls_async().await, 1);
    assert_eq!(other_calls.calls_async().await, 0);
    assert!(!credentials_file(&cfg).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn get_does_not_follow_a_302_to_another_host() {
    let other = MockServer::start_async().await;
    let other_calls = any_call(&other).await;
    let first = MockServer::start_async().await;
    let target = format!("{}/api/workspace", other.base_url());
    first
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace");
            then.status(302).header("location", &target);
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");

    let run = appf(
        &cfg,
        &[("APPFLOWY_ACCESS_TOKEN", SAVED_ACCESS)],
        &["--base-url", &first.base_url(), "workspaces"],
        None,
    )
    .await;

    assert!(!run.success, "{}", run.stdout);
    assert!(run.stderr.contains("redirect"), "{}", run.stderr);
    assert_eq!(other_calls.calls_async().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_http_to_a_host_that_is_not_loopback_needs_allow_http() {
    let server = MockServer::start_async().await;
    let calls = any_call(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    let address = format!("http://0.0.0.0:{}", server.port());
    let token = [("APPFLOWY_ACCESS_TOKEN", SAVED_ACCESS)];

    let refused = appf(&cfg, &token, &["--base-url", &address, "workspaces"], None).await;

    assert!(!refused.success, "{}", refused.stdout);
    assert!(
        refused.stderr.contains("--allow-http"),
        "{}",
        refused.stderr
    );
    assert_eq!(calls.calls_async().await, 0);

    let refused_from_environment = appf(
        &cfg,
        &[token[0], ("APPFLOWY_BASE_URL", &address)],
        &["workspaces"],
        None,
    )
    .await;

    assert!(
        !refused_from_environment.success,
        "{}",
        refused_from_environment.stdout
    );
    assert!(
        refused_from_environment.stderr.contains("--allow-http"),
        "{}",
        refused_from_environment.stderr
    );
    assert_eq!(calls.calls_async().await, 0);

    let allowed = appf(
        &cfg,
        &token,
        &["--allow-http", "--base-url", &address, "workspaces"],
        None,
    )
    .await;

    assert!(allowed.success, "{}", allowed.stderr);
    assert_eq!(calls.calls_async().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn login_makes_the_configuration_folder_with_mode_700_and_the_file_with_mode_600() {
    let server = MockServer::start_async().await;
    login_route(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("fresh").join("appf");

    let run = appf(
        &cfg,
        &LOGIN_ENV,
        &["--base-url", &server.base_url(), "login"],
        None,
    )
    .await;

    assert!(run.success, "{}", run.stderr);
    assert_eq!(mode(&cfg), 0o700);
    assert_eq!(mode(cfg.parent().unwrap()), 0o700);
    assert_eq!(mode(&credentials_file(&cfg)), 0o600);
    assert_eq!(file_names(&cfg), ["credentials.json"]);
    assert_eq!(saved(&cfg)["access_token"], "NEW-ACCESS");
}

#[tokio::test(flavor = "multi_thread")]
async fn login_keeps_the_mode_of_a_configuration_folder_that_exists() {
    let server = MockServer::start_async().await;
    login_route(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(0o750)).unwrap();

    let run = appf(
        &cfg,
        &LOGIN_ENV,
        &["--base-url", &server.base_url(), "login"],
        None,
    )
    .await;

    assert!(run.success, "{}", run.stderr);
    assert_eq!(mode(&cfg), 0o750);
    assert_eq!(mode(&credentials_file(&cfg)), 0o600);
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_temporary_file_does_not_receive_the_tokens() {
    let server = MockServer::start_async().await;
    login_route(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    let stale = cfg.join("credentials.json.tmp");
    std::fs::write(&stale, "old").unwrap();
    std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o644)).unwrap();

    let run = appf(
        &cfg,
        &LOGIN_ENV,
        &["--base-url", &server.base_url(), "login"],
        None,
    )
    .await;

    assert!(run.success, "{}", run.stderr);
    assert_eq!(std::fs::read_to_string(&stale).unwrap(), "old");
    assert_eq!(mode(&credentials_file(&cfg)), 0o600);
    assert_eq!(saved(&cfg)["access_token"], "NEW-ACCESS");
    assert_eq!(
        file_names(&cfg),
        ["credentials.json", "credentials.json.tmp"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn symlinked_temporary_file_does_not_receive_the_tokens() {
    let server = MockServer::start_async().await;
    login_route(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    let elsewhere = dir.path().join("elsewhere.txt");
    std::os::unix::fs::symlink(&elsewhere, cfg.join("credentials.json.tmp")).unwrap();

    let run = appf(
        &cfg,
        &LOGIN_ENV,
        &["--base-url", &server.base_url(), "login"],
        None,
    )
    .await;

    assert!(run.success, "{}", run.stderr);
    assert!(!elsewhere.exists());
    let written = std::fs::symlink_metadata(credentials_file(&cfg)).unwrap();
    assert!(written.file_type().is_file());
    assert_eq!(mode(&credentials_file(&cfg)), 0o600);
}

#[tokio::test(flavor = "multi_thread")]
async fn login_replaces_a_symlinked_credentials_file_and_leaves_its_target_alone() {
    let server = MockServer::start_async().await;
    login_route(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    let elsewhere = dir.path().join("elsewhere.txt");
    std::fs::write(&elsewhere, "untouched").unwrap();
    std::os::unix::fs::symlink(&elsewhere, credentials_file(&cfg)).unwrap();

    let run = appf(
        &cfg,
        &LOGIN_ENV,
        &["--base-url", &server.base_url(), "login"],
        None,
    )
    .await;

    assert!(run.success, "{}", run.stderr);
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "untouched");
    assert!(std::fs::symlink_metadata(credentials_file(&cfg))
        .unwrap()
        .file_type()
        .is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn credentials_file_that_others_can_read_is_refused_with_a_chmod_hint() {
    let server = MockServer::start_async().await;
    let calls = any_call(&server).await;
    let dir = tempfile::tempdir().unwrap();
    for open_mode in [0o644, 0o640, 0o604, 0o620, 0o666] {
        let cfg = dir.path().join(format!("cfg-{open_mode:o}"));
        write_credentials(&cfg, &server.base_url(), open_mode);

        let run = appf(&cfg, &[], &["workspaces"], None).await;

        assert!(!run.success, "{open_mode:o}: {}", run.stdout);
        assert!(
            run.stderr.contains("chmod 600 ~/"),
            "{open_mode:o}: {}",
            run.stderr
        );
        assert!(
            run.stderr.contains("Not signed in"),
            "{open_mode:o}: {}",
            run.stderr
        );
        assert!(
            !run.stderr.contains(&dir.path().display().to_string()),
            "{}",
            run.stderr
        );
        assert_eq!(run.stderr.matches("warning:").count(), 1, "{}", run.stderr);
    }
    assert_eq!(calls.calls_async().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn credentials_file_that_is_a_symbolic_link_is_refused() {
    let server = MockServer::start_async().await;
    let calls = any_call(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    write_credentials(&real, &server.base_url(), 0o600);
    let cfg = dir.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    std::os::unix::fs::symlink(credentials_file(&real), credentials_file(&cfg)).unwrap();

    let run = appf(&cfg, &[], &["workspaces"], None).await;

    assert!(!run.success, "{}", run.stdout);
    assert!(run.stderr.contains("symbolic link"), "{}", run.stderr);
    assert_eq!(calls.calls_async().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn private_credentials_file_is_used_without_a_warning() {
    let server = MockServer::start_async().await;
    let calls = any_call(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &server.base_url(), 0o600);

    let run = appf(&cfg, &[], &["workspaces"], None).await;

    assert!(run.success, "{}", run.stderr);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    assert_eq!(calls.calls_async().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn workspace_id_from_the_server_that_is_not_a_uuid_is_refused() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace");
            then.status(200).json_body(ok(json!([
                {"workspace_id": "../../gotrue/admin", "workspace_name": "Made Up"}
            ])));
        })
        .await;
    let moved = server
        .mock_async(|when, then| {
            when.path_includes("gotrue");
            then.status(200)
                .json_body(ok(json!({"view_id": "x", "children": []})));
        })
        .await;
    let folder = server
        .mock_async(|when, then| {
            when.path_includes("/folder");
            then.status(200)
                .json_body(ok(json!({"view_id": "x", "children": []})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    let token = [("APPFLOWY_ACCESS_TOKEN", SAVED_ACCESS)];
    let base_url = server.base_url();

    for arguments in [
        vec!["--base-url", &base_url, "tree"],
        vec!["--base-url", &base_url, "-w", "Made Up", "tree"],
    ] {
        let run = appf(&cfg, &token, &arguments, None).await;

        assert!(!run.success, "{}", run.stdout);
        assert!(run.stderr.contains("not a UUID"), "{}", run.stderr);
    }
    assert_eq!(moved.calls_async().await, 0);
    assert_eq!(folder.calls_async().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn text_from_the_server_cannot_steer_the_terminal() {
    let server = MockServer::start_async().await;
    let hostile = "user@example.com\u{1b}[2J\nerror: fake";
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/user/profile");
            then.status(200).json_body(ok(
                json!({"email": hostile, "name": hostile, "uid": hostile}),
            ));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &server.base_url(), 0o600);

    let run = appf(&cfg, &[], &["whoami"], None).await;

    assert!(run.success, "{}", run.stderr);
    assert!(
        run.stdout.contains("name: user@example.com"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains('\u{1b}'), "{}", run.stdout);
    assert!(!run.stdout.contains("\nerror:"), "{}", run.stdout);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_that_left_a_page_out_ends_with_an_error_after_its_summary() {
    let server = MockServer::start_async().await;
    let workspace = "00000000-0000-4000-8000-000000000001";
    let page = "00000000-0000-4000-8000-000000000002";
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{workspace}/folder"));
            then.status(200)
                .json_body(ok(json!({"view_id": workspace, "name": "", "children": [
                    {"view_id": "s", "name": "General", "is_space": true, "layout": 0, "children": [
                        {"view_id": page, "name": "Page\nerror: fake", "layout": 0, "children": []},
                    ]},
                ]})));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    write_credentials(&cfg, &server.base_url(), 0o600);
    let destination = dir.path().join("out").display().to_string();
    let export = ["-w", workspace, "export", "-o", destination.as_str()];

    let run = appf(&cfg, &[], &export, None).await;

    assert!(!run.success, "{}", run.stdout);
    assert!(run.stdout.contains("Wrote 0 pages to"), "{}", run.stdout);
    assert!(run.stdout.contains("1 failed"), "{}", run.stdout);
    assert!(
        run.stderr.contains("error: 1 page was not exported."),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains("\nerror: fake"), "{}", run.stderr);

    let run = appf(&cfg, &[], &[&["--json"], &export[..]].concat(), None).await;

    assert!(!run.success, "{}", run.stdout);
    let summary: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(summary["failed"], 1);
}
