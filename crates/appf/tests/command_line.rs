use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use httpmock::prelude::*;
use serde_json::{json, Value};

const WS: &str = "11111111-1111-1111-1111-111111111111";
const DOC: &str = "22222222-2222-2222-2222-222222222222";

fn appf(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_appf"));
    command
        .env_clear()
        .env("APPF_CONFIG_DIR", home.join("config"))
        .env("HOME", home)
        .envs(std::env::var_os("SYSTEMROOT").map(|folder| ("SYSTEMROOT", folder)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn error_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn the_version_names_the_commit_when_the_build_was_given_one() {
    let home = tempfile::tempdir().unwrap();
    let output = appf(home.path()).arg("--version").output().unwrap();
    let number = env!("CARGO_PKG_VERSION");
    let expected = match option_env!("APPF_COMMIT") {
        Some(commit) if !commit.is_empty() => format!("appf {number} ({commit})"),
        _ => format!("appf {number}"),
    };
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        expected.as_str()
    );
}

#[test]
fn a_usage_error_is_json_when_json_is_asked_for() {
    let home = tempfile::tempdir().unwrap();
    let output = appf(home.path())
        .args(["doc", "fly", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&output.stderr).expect("JSON on standard error");
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .starts_with("unrecognized subcommand 'fly'"),
        "{error}"
    );

    let plain = appf(home.path()).args(["doc", "fly"]).output().unwrap();
    assert_eq!(plain.status.code(), Some(2));
    assert!(error_text(&plain).starts_with("error: unrecognized subcommand 'fly'"));

    let help = appf(home.path())
        .args(["--json", "--help"])
        .output()
        .unwrap();
    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage: appf"));
}

#[test]
fn a_byte_order_mark_does_not_reach_the_document() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/gotrue/token");
        then.status(200).json_body(json!({
            "access_token": "a.b.c", "refresh_token": "r", "expires_in": 3600,
            "user": {"id": WS, "email": "user@example.com"},
        }));
    });
    let heading = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view/{DOC}/append-block"))
            .body_includes("\"heading\"")
            .body_includes("\"New\"")
            .body_excludes("\u{feff}");
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok", "data": null}));
    });
    let file = home.path().join("page.md");
    std::fs::write(&file, "\u{feff}# New\n").unwrap();
    let signed_in = || {
        let mut command = appf(home.path());
        command
            .env("APPFLOWY_EMAIL", "user@example.com")
            .env("APPFLOWY_PASSWORD", "made-up")
            .args([
                "--base-url",
                &server.base_url(),
                "-w",
                WS,
                "doc",
                "append",
                DOC,
            ]);
        command
    };
    let from_file = signed_in().arg("--file").arg(&file).output().unwrap();
    assert!(from_file.status.success(), "{}", error_text(&from_file));
    heading.assert_calls(1);

    let mut child = signed_in().stdin(Stdio::piped()).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all("\u{feff}# New\n".as_bytes())
        .unwrap();
    let from_pipe = child.wait_with_output().unwrap();
    assert!(from_pipe.status.success(), "{}", error_text(&from_pipe));
    heading.assert_calls(2);
}
