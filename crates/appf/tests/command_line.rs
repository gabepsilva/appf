use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use httpmock::prelude::*;
use serde_json::{json, Value};

const WS: &str = "11111111-1111-1111-1111-111111111111";
const DOC: &str = "22222222-2222-2222-2222-222222222222";
const PAGE: &str = "33333333-3333-3333-3333-333333333333";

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
fn the_version_names_the_build_when_it_was_given_one() {
    let home = tempfile::tempdir().unwrap();
    let output = appf(home.path()).arg("--version").output().unwrap();
    let number = env!("CARGO_PKG_VERSION");
    let expected = match option_env!("APPF_BUILD") {
        Some(build) if !build.is_empty() => format!("appf {number} ({build})"),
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
fn the_help_of_each_command_that_reads_a_line_of_text_names_underline_and_strikethrough() {
    let home = tempfile::tempdir().unwrap();
    for command in [
        &["save"][..],
        &["doc", "append"],
        &["doc", "add"],
        &["doc", "set-text"],
    ] {
        let output = appf(home.path())
            .args(command)
            .arg("--help")
            .output()
            .unwrap();
        let help = String::from_utf8_lossy(&output.stdout);
        for mark in [
            "<u>underline</u>",
            "~~strikethrough~~",
            "**bold**",
            "*italic*",
        ] {
            assert!(help.contains(mark), "{command:?} does not name {mark}");
        }
    }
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
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/view/{DOC}"));
        then.status(200).json_body(json!({
            "code": 0, "message": "ok", "data": {"view_id": DOC, "is_locked": false},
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

#[test]
fn a_refused_image_width_uploads_and_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("a.png");
    std::fs::write(&file, b"made-up picture").unwrap();
    let file = file.to_str().unwrap();
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/gotrue/token");
        then.status(200).json_body(json!({
            "access_token": "a.b.c", "refresh_token": "r", "expires_in": 3600,
            "user": {"id": WS, "email": "user@example.com"},
        }));
    });
    let after_sign_in = server.mock(|when, then| {
        when.path_prefix("/api");
        then.status(500);
    });
    let image: &[&str] = &["image", DOC];
    let add_image: &[&str] = &["add", DOC, "image"];
    for (command, width, refusal) in [
        (image, "0", "invalid value '0' for '--width <PIXELS>'"),
        (image, "-5", "invalid value '-5' for '--width <PIXELS>'"),
        (image, "wide", "invalid value 'wide' for '--width <PIXELS>'"),
        (add_image, "0", "invalid value '0' for '--width <PIXELS>'"),
        (add_image, "-5", "invalid value '-5' for '--width <PIXELS>'"),
        (
            add_image,
            "wide",
            "invalid value 'wide' for '--width <PIXELS>'",
        ),
        (
            &["add", DOC, "video"],
            "320",
            "--width does not go with `video`",
        ),
        (
            &["add", DOC, "gallery"],
            "320",
            "--width does not go with `gallery`",
        ),
        (
            &["video", DOC],
            "320",
            "unexpected argument '--width' found",
        ),
    ] {
        let output = appf(home.path())
            .env("APPFLOWY_EMAIL", "user@example.com")
            .env("APPFLOWY_PASSWORD", "made-up")
            .args(["--base-url", &server.base_url(), "-w", WS, "doc"])
            .args(command)
            .args(["--file", file, "--width", width])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{command:?} --width {width}");
        let error = error_text(&output);
        assert!(
            error.contains(refusal),
            "{command:?} --width {width}: {error}"
        );
    }
    after_sign_in.assert_calls(0);
}

#[test]
fn a_text_that_starts_with_a_dash_is_a_value_and_not_an_option() {
    let home = tempfile::tempdir().unwrap();
    let lines: &[&[&str]] = &[
        &["doc", "append", "P", "- Item"],
        &["doc", "append", "P", "-x", "--smart-symbols"],
        &["save", "P", "- Title", "--content", "- Item"],
        &["doc", "add", "P", "paragraph", "- Item"],
        &[
            "doc",
            "add",
            "P",
            "paragraph",
            "-x and more",
            "--index",
            "0",
        ],
        &["doc", "add", "P", "math", "--formula", "-x^2"],
        &["doc", "add", "P", "inline-math", "--formula", "-1"],
        &[
            "doc", "add", "P", "columns", "--text", "- a", "--text", "-b",
        ],
        &["doc", "add", "P", "sub-page", "--name", "- Name"],
        &["doc", "set-text", "P", "B", "- new text"],
        &["doc", "rm-block", "P", "-abcdefghi"],
        &["doc", "comment", "add", "P", "-B", "- a comment"],
        &["doc", "comment", "add", "P", "B", "-x", "--on", "-y"],
        &[
            "doc", "comment", "add", "P", "B", "x", "--on", "- y", "--nth", "2",
        ],
        &["doc", "comment", "reply", "P", "C", "- a reply"],
        &["doc", "comment", "reply", "P", "C", "-x"],
        &["doc", "text-color", "P", "B", "rose", "--match", "-x"],
        &["doc", "text-background", "P", "B", "rose", "--match", "- x"],
        &[
            "doc",
            "video",
            "P",
            "--url",
            "https://example.com/v.mp4",
            "--name",
            "-v",
        ],
        &[
            "db",
            "row",
            "add",
            "D",
            "--cell",
            "Notes=- x",
            "--doc",
            "- y",
        ],
        &[
            "db",
            "row",
            "upsert",
            "D",
            "--key",
            "-k",
            "--cell",
            "-Field=-1",
        ],
        &["db", "field", "add", "D", "-Field"],
        &["db", "field", "rename", "D", "F", "- New"],
        &["db", "field", "option", "add", "D", "F", "-a", "- b"],
        &["search", "-x"],
        &["page", "create", "P", "- Name"],
        &["page", "rename", "P", "-Name"],
        &["page", "duplicate", "P", "--suffix", "- copy"],
        &["import", "P", "notes.md", "--title", "- Title"],
    ];
    for line in lines {
        let output = appf(home.path()).args(*line).output().unwrap();
        let error = error_text(&output);
        assert_eq!(output.status.code(), Some(1), "{line:?}: {error}");
        assert!(error.contains("Not signed in"), "{line:?}: {error}");
    }
}

#[test]
fn doc_append_takes_its_text_as_an_argument_or_from_a_file_and_not_as_content() {
    let home = tempfile::tempdir().unwrap();
    let append = |arguments: &[&str]| {
        let output = appf(home.path())
            .args(["doc", "append", "P"])
            .args(arguments)
            .output()
            .unwrap();
        (output.status.code(), error_text(&output))
    };
    let (code, error) = append(&["A note"]);
    assert!(
        code == Some(1) && error.contains("Not signed in"),
        "{error}"
    );
    for (old, reason) in [
        (
            &["--content", "A note"][..],
            "append [OPTIONS] <PATH> [TEXT]",
        ),
        (&["--content=A note"], "no --content"),
    ] {
        let (code, error) = append(old);
        assert!(code == Some(2) && error.contains(reason), "{error}");
    }
    let (code, error) = append(&["A note", "--file", "f.md"]);
    assert!(
        code == Some(2) && error.contains("cannot be used with"),
        "{error}"
    );
}

#[test]
fn the_help_of_every_doc_command_that_takes_a_row_names_it() {
    let home = tempfile::tempdir().unwrap();
    let help = |command: &[&str]| {
        let output = appf(home.path())
            .arg("doc")
            .args(command)
            .arg("--help")
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    for command in [
        &["get"][..],
        &["blocks"],
        &["append"],
        &["video"],
        &["image"],
        &["rm-block"],
        &["add"],
        &["set-text"],
        &["move-block"],
        &["comment", "list"],
        &["comment", "add"],
        &["comment", "reply"],
        &["comment", "resolve"],
        &["comment", "delete"],
        &["text-color"],
        &["text-background"],
        &["block-background"],
        &["callout-text-color"],
        &["callout-icon"],
        &["font"],
        &["image-width"],
        &["align"],
        &["duplicate"],
        &["turn-into"],
        &["table"],
        &["toggle"],
        &["columns"],
    ] {
        assert!(help(command).contains("row:<ROW_ID>"), "{command:?}");
    }
    assert!(!help(&["link"]).contains("row:<ROW_ID>"));
}

fn signed_in_at(home: &Path, server: &MockServer) -> Command {
    let mut command = appf(home);
    command
        .env("APPFLOWY_EMAIL", "user@example.com")
        .env("APPFLOWY_PASSWORD", "made-up")
        .args(["--base-url", &server.base_url(), "-w", WS]);
    command
}

fn server_with_one_page(server: &MockServer) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(POST).path("/gotrue/token");
        then.status(200).json_body(json!({
            "access_token": "a.b.c", "refresh_token": "r", "expires_in": 3600,
            "user": {"id": WS, "email": "user@example.com"},
        }));
    });
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/folder"));
        then.status(200).json_body(json!({"code": 0, "message": "ok", "data": {
            "view_id": WS, "name": "Workspace", "layout": 0,
            "children": [{"view_id": DOC, "name": "General", "is_space": true, "layout": 0, "children": [
                {"view_id": PAGE, "name": "Notes", "layout": 0, "children": []},
            ]}],
        }}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/view/{DOC}"));
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok", "data": {
                "view_id": DOC, "name": "General", "layout": 0, "is_locked": false, "children": [],
            }}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/database"));
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok", "data": []}));
    });
    server.mock(|when, then| {
        when.path_prefix("/api")
            .is_false(|request| matches!(request.method().as_str(), "GET" | "HEAD" | "OPTIONS"));
        then.status(500);
    })
}

#[test]
fn an_empty_page_path_is_refused_as_that_by_every_command_that_takes_one() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start();
    let writes = server_with_one_page(&server);
    let local = home.path().join("made-up.md");
    std::fs::write(&local, "text\n").unwrap();
    let local = local.to_str().unwrap();
    let out = home.path().join("out");
    let out = out.to_str().unwrap();
    let block = "block";
    let commands: &[&[&str]] = &[
        &["ls", ""],
        &["tree", ""],
        &["export", "", "-o", out],
        &["doc", "get", ""],
        &["doc", "blocks", ""],
        &["doc", "append", "", "x"],
        &["doc", "image", "", "--url", "https://example.com/a.png"],
        &["doc", "video", "", "--url", "https://example.com/a.mp4"],
        &["doc", "rm-block", "", block],
        &["doc", "add", "", "divider"],
        &["doc", "add", DOC, "page-link", "--page", ""],
        &["doc", "add", DOC, "linked-grid", "--db", ""],
        &["doc", "set-text", "", block, "x"],
        &["doc", "move-block", "", block, "--top"],
        &["doc", "comment", "list", ""],
        &["doc", "comment", "add", "", block, "x"],
        &["doc", "text-color", "", block, "rose"],
        &["doc", "block-background", "", block, "rose"],
        &["doc", "callout-icon", "", block, "💡"],
        &["doc", "font", "", block, "Lora"],
        &["doc", "duplicate", "", block],
        &["doc", "link", "", block],
        &["page", "create", "", "name"],
        &["page", "create", "General", "name", "--after", ""],
        &["page", "info", ""],
        &["page", "rename", "", "name"],
        &["page", "move", "", "General"],
        &["page", "move", "General", ""],
        &["page", "trash", ""],
        &["page", "restore", ""],
        &["page", "duplicate", ""],
        &["page", "icon", "", "🚀"],
        &["page", "cover", "", "blue"],
        &["page", "favorite", ""],
        &["page", "unfavorite", ""],
        &["page", "lock", ""],
        &["page", "unlock", ""],
        &["page", "width", "", "full"],
        &["page", "history", ""],
        &["page", "publish", ""],
        &["page", "unpublish", "", "--yes"],
        &["page", "published", ""],
        &["page", "share", "list", ""],
        &["page", "share", "link", ""],
        &["site", "homepage", ""],
        &["space", "rename", "", "name"],
        &["space", "icon", "", "--remove"],
        &["file", "ls", ""],
        &["file", "upload", local, "--to", ""],
        &["file", "url", "", "a.png"],
        &["file", "info", "", "a.png"],
        &["file", "rm", "", "a.png", "--yes"],
        &["file", "download", "", "a.png", "-o", out],
        &["db", "fields", ""],
        &["db", "rows", ""],
        &["db", "row", "get", "", DOC],
        &["db", "view", "list", ""],
    ];
    let mut wrong = Vec::new();
    for command in commands {
        let output = signed_in_at(home.path(), &server)
            .args(*command)
            .output()
            .unwrap();
        let error = error_text(&output);
        if output.status.success() || !error.contains("The path is empty") {
            wrong.push(format!("{command:?}: {error}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    writes.assert_calls(0);
}

#[test]
fn a_command_that_needs_a_page_refuses_the_workspace_root() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start();
    let writes = server_with_one_page(&server);
    for command in [
        &["doc", "get", "/"][..],
        &["doc", "append", "//", "x"],
        &["page", "info", "/"],
        &["page", "share", "list", "/"],
        &["page", "share", "link", "/"],
        &["page", "share", "link", WS],
        &["page", "publish", "/"],
        &["file", "ls", "/"],
    ] {
        let output = signed_in_at(home.path(), &server)
            .args(command)
            .output()
            .unwrap();
        let error = error_text(&output);
        assert!(
            !output.status.success() && error.contains("is the workspace itself"),
            "{command:?}: {error}"
        );
    }
    let listed = signed_in_at(home.path(), &server)
        .args(["ls", "/"])
        .output()
        .unwrap();
    assert!(listed.status.success(), "{}", error_text(&listed));
    writes.assert_calls(0);
}

fn serve_one_icon(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path("/af_icons/icons.json");
        then.status(200)
            .json_body(json!({"mail": [{"id": "mail/send-email", "name": "send-email"}]}));
    });
}

#[test]
fn save_gives_the_id_of_the_new_page_where_page_create_does() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start();
    let saved = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view"));
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok", "data": {"view_id": PAGE}}));
    });
    server_with_one_page(&server);
    let output = signed_in_at(home.path(), &server)
        .args(["--json", "save", "General", "T", "--content", "x"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", error_text(&output));
    saved.assert_calls(1);
    let answer: Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(answer["view_id"], json!(PAGE), "{answer}");
    assert_eq!(answer["page"]["view_id"], json!(PAGE), "{answer}");
}

#[test]
fn an_icon_name_the_web_app_does_not_have_is_refused_before_anything_is_written() {
    let home = tempfile::tempdir().unwrap();
    let server = MockServer::start();
    let writes = server_with_one_page(&server);
    serve_one_icon(&server);
    let name = "interface_essential/nope";
    for command in [
        &["page", "icon", PAGE, "--icon", name][..],
        &["space", "create", "Made up", "--icon", name],
        &["space", "icon", "General", name],
        &["doc", "add", PAGE, "callout", "x", "--icon", name],
        &["doc", "callout-icon", PAGE, "block", "--icon", name],
    ] {
        let output = signed_in_at(home.path(), &server)
            .args(command)
            .output()
            .unwrap();
        let error = error_text(&output);
        assert!(
            !output.status.success()
                && error.contains("The web app has no icon named 'interface_essential/nope'"),
            "{command:?}: {error}"
        );
    }
    writes.assert_calls(0);
}

#[test]
fn a_listed_icon_name_is_written_and_one_that_cannot_be_checked_is_written_with_a_warning() {
    let home = tempfile::tempdir().unwrap();
    for (served, name, warned) in [
        (true, "mail/send-email", false),
        (false, "mail/unchecked", true),
    ] {
        let server = MockServer::start();
        let written = server.mock(|when, then| {
            when.method(PATCH)
                .path(format!("/api/workspace/{WS}/spaces/{DOC}"));
            then.status(200)
                .json_body(json!({"code": 0, "message": "ok", "data": null}));
        });
        server_with_one_page(&server);
        if served {
            serve_one_icon(&server);
        }
        let output = signed_in_at(home.path(), &server)
            .args(["space", "icon", "General", name])
            .output()
            .unwrap();
        let error = error_text(&output);
        assert!(output.status.success(), "{error}");
        assert_eq!(error.contains("was not checked"), warned, "{error}");
        written.assert_calls(1);
    }
}
