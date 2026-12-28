mod common;

use std::path::Path;

use appf_sync::cmd_import_csv;
use appf_sync::csv_import::{create_request, database_name, is_csv, read_status, Progress};
use appf_sync::import_retry::shell_word;
use common::{counted_answers, ctx, ok};
use httpmock::prelude::*;
use serde_json::json;

const PARENT: &str = "a0000004-0000-4000-8000-000000000004";
const TASK: &str = "c0000001-0000-4000-8000-000000000001";
const GRID: &str = "c0000002-0000-4000-8000-000000000002";
const PAGE: &str = "c0000003-0000-4000-8000-000000000003";
const DATABASE: &str = "c0000004-0000-4000-8000-000000000004";
const BASE: &str = "/api/workspace/ws/database/import/csv";
const SECOND_TASK: &str = "c0000005-0000-4000-8000-000000000005";
const LEFT_BEHIND: &str = "c0000006-0000-4000-8000-000000000006";
const UNDONE: &str =
    "Workspace changed during import; retry the import to include the latest pages";

#[test]
fn the_request_asks_for_a_new_grid_read_as_the_web_app_reads_a_file() {
    let request = create_request(42, PARENT, "Fruit");
    assert_eq!(
        request,
        json!({
            "content_length": 42, "mode": "create", "parent_view_id": PARENT, "name": "Fruit",
            "layout": "grid",
            "csv": {"has_header": true, "delimiter": ",", "quote": "\"", "escape": "\\",
                    "encoding": "utf-8", "trim": false}
        })
    );
}

#[test]
fn the_grid_is_named_after_the_file_unless_a_title_is_given() {
    assert_eq!(
        database_name(Path::new("dir/fruit.list.csv"), None),
        "fruit.list"
    );
    assert_eq!(database_name(Path::new("fruit.csv"), Some("Food")), "Food");
}

#[test]
fn only_an_existing_file_ending_in_csv_is_a_csv_import() {
    let folder = tempfile::tempdir().unwrap();
    let upper = folder.path().join("DATA.CSV");
    std::fs::write(&upper, "a\n").unwrap();
    assert!(is_csv(&upper));
    assert!(!is_csv(&folder.path().join("missing.csv")));
    let named_csv = folder.path().join("notes.csv");
    std::fs::create_dir(&named_csv).unwrap();
    assert!(!is_csv(&named_csv));
}

#[test]
fn the_status_waits_finishes_or_fails_with_the_reason() {
    let pending = json!({"task_id": TASK, "status": "Pending", "progress": {"rows_processed": 0}});
    assert!(matches!(
        read_status(&pending, "Fruit").unwrap(),
        Progress::Waiting
    ));
    let done = json!({"task_id": TASK, "status": "Completed", "view_id": GRID,
        "database_id": DATABASE, "progress": {"rows_processed": 3, "rows_total": 3}});
    let Progress::Done(done) = read_status(&done, "Fruit").unwrap() else {
        panic!("not done");
    };
    assert_eq!((done.view_id.as_str(), done.rows), (GRID, 3));
    let failed = json!({"status": "Failed", "error": "CSV column count mismatch"});
    let error = read_status(&failed, "Fruit").err().unwrap().to_string();
    assert!(error.contains("CSV column count mismatch"), "{error}");
    let cancelled = json!({"status": "Cancel"});
    assert!(read_status(&cancelled, "Fruit").is_err());
}

fn write_csv(folder: &Path) -> String {
    let file = folder.join("fruit.csv");
    std::fs::write(&file, "Name,Count\nApple,3\n").unwrap();
    file.to_string_lossy().into_owned()
}

fn parent_lookup(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path("/api/workspace/ws/folder");
        then.status(200).json_body(ok(json!({
            "view_id": "ws", "name": "Workspace", "layout": 0, "children": [
                {"view_id": PARENT, "name": "General", "is_space": true, "layout": 0, "children": []}
            ]
        })));
    });
}

#[tokio::test]
async fn a_csv_file_is_uploaded_and_the_new_grid_is_given_with_its_sidebar_page() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let upload = server.url("/storage/upload");
    let create = server.mock(|when, then| {
        when.method(POST)
            .path(BASE)
            .json_body_includes(json!({"name": "fruit", "parent_view_id": PARENT}).to_string());
        then.status(200).json_body(ok(json!({
            "task_id": TASK, "presigned_url": upload, "expires_in_secs": 1800
        })));
    });
    let put = server.mock(|when, then| {
        when.method(PUT)
            .path("/storage/upload")
            .header("content-type", "text/csv")
            .body("Name,Count\nApple,3\n");
        then.status(200);
    });
    server.mock(|when, then| {
        when.method(GET).path(format!("{BASE}/{TASK}"));
        then.status(200).json_body(ok(json!({
            "task_id": TASK, "status": "Completed", "view_id": GRID, "database_id": DATABASE,
            "progress": {"rows_processed": 1, "rows_total": 1}
        })));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/ws/page-view/{GRID}"));
        then.status(200).json_body(ok(json!({"view": {
            "view_id": GRID, "name": "Grid", "parent_view_id": PAGE
        }})));
    });
    let folder = tempfile::tempdir().unwrap();
    let c = ctx(&server).await;
    let done = cmd_import_csv(&c, "ws", "General", &write_csv(folder.path()), false, None)
        .await
        .unwrap();
    create.assert();
    put.assert();
    assert_eq!(
        (done.page_view_id.as_str(), done.view_id.as_str(), done.rows),
        (PAGE, GRID, 1)
    );
    assert_eq!(done.name, "fruit");
}

#[tokio::test]
async fn a_failed_import_is_cancelled_on_the_server() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let upload = server.url("/storage/upload");
    server.mock(|when, then| {
        when.method(POST).path(BASE);
        then.status(200)
            .json_body(ok(json!({"task_id": TASK, "presigned_url": upload})));
    });
    server.mock(|when, then| {
        when.method(PUT).path("/storage/upload");
        then.status(403).body("<Error>AccessDenied</Error>");
    });
    let cancel = server.mock(|when, then| {
        when.method(POST).path(format!("{BASE}/{TASK}/cancel"));
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok"}));
    });
    let folder = tempfile::tempdir().unwrap();
    let c = ctx(&server).await;
    let error = cmd_import_csv(&c, "ws", "General", &write_csv(folder.path()), false, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("403"), "{error}");
    cancel.assert();
}

#[tokio::test]
async fn no_assets_and_the_workspace_root_are_refused_before_any_request() {
    let server = MockServer::start_async().await;
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(500);
    });
    let folder = tempfile::tempdir().unwrap();
    let file = write_csv(folder.path());
    let c = ctx(&server).await;
    assert!(cmd_import_csv(&c, "ws", "General", &file, true, None)
        .await
        .is_err());
    assert!(cmd_import_csv(&c, "ws", "/", &file, false, None)
        .await
        .is_err());
    assert_eq!(any.calls(), 0);
}

#[test]
fn a_failure_the_server_asks_to_retry_and_that_names_no_database_kept_nothing() {
    let undone = json!({"task_id": TASK, "status": "Failed", "error": UNDONE,
        "database_id": null, "view_id": null, "progress": {"rows_processed": 2}});
    let Progress::KeptNothing(why) = read_status(&undone, "Fruit").unwrap() else {
        panic!("not read as a failure that kept nothing");
    };
    assert_eq!(why, UNDONE);
    let with_database = json!({"status": "Failed", "error": UNDONE, "database_id": DATABASE});
    assert!(read_status(&with_database, "Fruit").is_err());
    let with_view = json!({"status": "Failed", "error": UNDONE, "view_id": GRID});
    assert!(read_status(&with_view, "Fruit").is_err());
    let refused = json!({"status": "Failed", "error": "CSV column count mismatch"});
    assert!(read_status(&refused, "Fruit").is_err());
}

fn import_tasks<'a>(server: &'a MockServer, tasks: &[&str]) -> httpmock::Mock<'a> {
    let upload = server.url("/storage/upload");
    let answers = tasks
        .iter()
        .map(|task| json!({"task_id": task, "presigned_url": upload}))
        .collect();
    server.mock(|when, then| {
        when.method(POST).path(BASE);
        then.respond_with(counted_answers(answers));
    })
}

fn task_status(server: &MockServer, task: &str, status: serde_json::Value) {
    server.mock(|when, then| {
        when.method(GET).path(format!("{BASE}/{task}"));
        then.status(200).json_body(ok(status));
    });
}

fn undone(task: &str) -> serde_json::Value {
    json!({"task_id": task, "status": "Failed", "error": UNDONE, "database_id": null,
           "view_id": null, "progress": {"rows_processed": 1, "rows_total": 1}})
}

fn uploads_and_grid_page(server: &MockServer) {
    server.mock(|when, then| {
        when.method(PUT).path("/storage/upload");
        then.status(200);
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/ws/page-view/{GRID}"));
        then.status(200).json_body(ok(json!({"view": {
            "view_id": GRID, "name": "Grid", "parent_view_id": PAGE
        }})));
    });
}

#[tokio::test]
async fn a_csv_import_the_server_undid_is_tried_again_and_then_imported() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    uploads_and_grid_page(&server);
    let create = import_tasks(&server, &[TASK, SECOND_TASK]);
    task_status(&server, TASK, undone(TASK));
    task_status(
        &server,
        SECOND_TASK,
        json!({"task_id": SECOND_TASK, "status": "Completed", "view_id": GRID,
               "database_id": DATABASE, "progress": {"rows_processed": 1, "rows_total": 1}}),
    );
    let folder = tempfile::tempdir().unwrap();
    let c = ctx(&server).await;
    let done = cmd_import_csv(&c, "ws", "General", &write_csv(folder.path()), false, None)
        .await
        .unwrap();
    assert_eq!(create.calls(), 2);
    assert_eq!(
        (
            done.task_id.as_str(),
            done.view_id.as_str(),
            done.page_view_id.as_str()
        ),
        (SECOND_TASK, GRID, PAGE)
    );
}

#[tokio::test]
async fn a_csv_import_the_server_undoes_every_time_stops_after_three_tries_and_gives_the_command() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    uploads_and_grid_page(&server);
    let create = import_tasks(&server, &[TASK]);
    task_status(&server, TASK, undone(TASK));
    let folder = tempfile::tempdir().unwrap();
    let file = write_csv(folder.path());
    let c = ctx(&server).await;
    let error = cmd_import_csv(&c, "ws", "General", &file, false, Some("My fruit"))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(create.calls(), 3);
    assert!(error.contains("in 3 tries"), "{error}");
    assert!(error.contains(UNDONE), "{error}");
    assert!(
        error.ends_with(&format!(
            "appf --workspace ws import {PARENT} {} --title 'My fruit'",
            shell_word(&file)
        )),
        "{error}"
    );
}

#[tokio::test]
async fn a_failed_csv_import_after_which_a_page_appeared_is_not_tried_again() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/api/workspace/ws/folder")
            .query_param_missing("root_view_id");
        then.status(200).json_body(ok(json!({
            "view_id": "ws", "name": "Workspace", "layout": 0, "children": [
                {"view_id": PARENT, "name": "General", "is_space": true, "layout": 0, "children": []}
            ]
        })));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/api/workspace/ws/folder")
            .query_param("root_view_id", PARENT);
        then.respond_with(counted_answers(vec![
            json!({"view_id": PARENT, "children": []}),
            json!({"view_id": PARENT, "children": [{"view_id": LEFT_BEHIND, "name": "fruit"}]}),
        ]));
    });
    uploads_and_grid_page(&server);
    let create = import_tasks(&server, &[TASK, SECOND_TASK]);
    task_status(&server, TASK, undone(TASK));
    let folder = tempfile::tempdir().unwrap();
    let c = ctx(&server).await;
    let error = cmd_import_csv(&c, "ws", "General", &write_csv(folder.path()), false, None)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(create.calls(), 1);
    assert!(error.contains(&format!("{LEFT_BEHIND}  fruit")), "{error}");
    assert!(error.contains(&format!("appf ls {PARENT}")), "{error}");
    assert!(error.contains("appf did not try again"), "{error}");
}

#[tokio::test]
async fn a_page_of_a_failed_csv_import_that_appears_during_the_wait_stops_the_next_try() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/api/workspace/ws/folder")
            .query_param_missing("root_view_id");
        then.status(200).json_body(ok(json!({
            "view_id": "ws", "name": "Workspace", "layout": 0, "children": [
                {"view_id": PARENT, "name": "General", "is_space": true, "layout": 0, "children": []}
            ]
        })));
    });
    let none = json!({"view_id": PARENT, "children": []});
    let late = json!({"view_id": PARENT, "children": [{"view_id": LEFT_BEHIND, "name": "fruit"}]});
    server.mock(|when, then| {
        when.method(GET)
            .path("/api/workspace/ws/folder")
            .query_param("root_view_id", PARENT);
        then.respond_with(counted_answers(vec![none.clone(), none, late]));
    });
    uploads_and_grid_page(&server);
    let create = import_tasks(&server, &[TASK, SECOND_TASK]);
    task_status(&server, TASK, undone(TASK));
    let folder = tempfile::tempdir().unwrap();
    let c = ctx(&server).await;
    let error = cmd_import_csv(&c, "ws", "General", &write_csv(folder.path()), false, None)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(create.calls(), 1);
    assert!(error.contains(&format!("{LEFT_BEHIND}  fruit")), "{error}");
    assert!(error.contains("appf did not try again"), "{error}");
}
