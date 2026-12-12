#![cfg(unix)]

use std::process::Stdio;

use httpmock::prelude::*;
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
async fn login_on_unix_writes_nothing_on_standard_error() {
    let server = MockServer::start_async().await;
    let login = server
        .mock_async(|when, then| {
            when.method(POST).path("/gotrue/token");
            then.status(200).json_body(json!({
                "access_token": "MADE-UP-ACCESS",
                "refresh_token": "MADE-UP-REFRESH",
                "expires_in": 3600,
            }));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();

    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_appf"))
        .env_clear()
        .env("HOME", dir.path())
        .env("APPF_CONFIG_DIR", dir.path().join("cfg"))
        .env("APPFLOWY_EMAIL", "user@example.com")
        .env("APPFLOWY_PASSWORD", "MADE-UP-PASSWORD")
        .args(["--base-url", &server.base_url(), "login"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(login.calls_async().await, 1);
}
