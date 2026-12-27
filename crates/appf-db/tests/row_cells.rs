use std::sync::{Arc, Mutex};

use appf_core::{AppFlowyClient, Ctx};
use appf_db::{run, Cmd};
use clap::Parser;
use httpmock::prelude::*;
use httpmock::Mock;
use serde_json::{json, Value};
use yrs::updates::decoder::Decode;
use yrs::{Any, Doc, In, Map, MapPrelim, Out, ReadTxn, StateVector, Transact, Update};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const DB: &str = "a0000002-0000-4000-8000-000000000002";
const VIEW: &str = "a0000003-0000-4000-8000-000000000003";
const ROW: &str = "a0000007-0000-4000-8000-000000000007";
const ROW_OF_KEY_K1: &str = "9a403098-445c-4b4f-a936-2fc7c64dc738";
const ROW_OF_RAW_KEY_K1: &str = "23a5c7ae-d371-ee8d-e39a-1fd7542f5091";
const USER: &str = "a0000009-0000-4000-8000-000000000009";

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

async fn ctx_printing(server: &MockServer, json: bool) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, json, Some(WS.into()))
}

async fn exec(server: &MockServer, args: &[&str]) -> appf_core::Result<()> {
    let mut line = vec!["appf", "db", "row"];
    line.extend(args);
    let cli = Cli::try_parse_from(line).expect("parse");
    run(&ctx_printing(server, true).await, cli.cmd).await
}

fn ok(data: Value) -> Value {
    json!({"data": data, "code": 0, "message": "ok"})
}

async fn mock_database(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database"));
            then.status(200).json_body(ok(json!([
                {"id": DB, "views": [{"view_id": VIEW, "name": "Grid", "layout": 1}]}
            ])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database/{DB}/fields"));
            then.status(200).json_body(ok(json!([
                {"id": "f1", "name": "Name", "field_type": "RichText", "field_type_id": 0, "type_option": {}, "is_primary": true},
                {"id": "f2", "name": "N", "field_type": "Number", "field_type_id": 1, "type_option": {}, "is_primary": false},
                {"id": "f3", "name": "Due", "field_type": "DateTime", "field_type_id": 2, "type_option": {}, "is_primary": false},
                {"id": "f4", "name": "Tasks", "field_type": "Checklist", "field_type_id": 7, "type_option": {}, "is_primary": false},
                {"id": "f5", "name": "Tags", "field_type": "MultiSelect", "field_type_id": 4,
                 "type_option": {"content": {"options": [{"id": "o1", "name": "red"}, {"id": "o2", "name": "blue"}]}}, "is_primary": false},
                {"id": "f6", "name": "Done", "field_type": "Checkbox", "field_type_id": 5, "type_option": {}, "is_primary": false},
                {"id": "f7", "name": "Made", "field_type": "CreatedTime", "field_type_id": 9, "type_option": {}, "is_primary": false},
                {"id": "f8", "name": "Files", "field_type": "Media", "field_type_id": 14, "type_option": {}, "is_primary": false}
            ])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"))
                .query_param("ids", ROW);
            then.status(200)
                .json_body(ok(json!([{"id": ROW, "cells": {"Name": "x"}}])));
        })
        .await;
}

fn awareness_id() -> String {
    appf_core::reminders::user_awareness_id(USER, WS).expect("an id")
}

fn your_reminders(reminders: &[(&str, i64)]) -> Doc {
    let doc = Doc::new();
    for (id, scheduled_at) in reminders {
        appf_core::reminders::add_reminder(
            &doc,
            &appf_core::reminders::NewReminder {
                id,
                view_id: VIEW,
                row_id: ROW,
                scheduled_at: *scheduled_at,
                include_time: true,
                now: 0,
            },
        );
    }
    doc
}

async fn mock_your_reminders<'a>(server: &'a MockServer, doc: &Doc) -> (Mock<'a>, Bodies) {
    mock_reading_your_reminders(server, doc).await;
    let path = format!(
        "/api/workspace/v1/{WS}/collab/{}/web-update",
        awareness_id()
    );
    mock_keeping_bodies(server, POST, path, Value::Null).await
}

async fn mock_failing_your_reminders<'a>(server: &'a MockServer, doc: &Doc) -> Mock<'a> {
    mock_reading_your_reminders(server, doc).await;
    let path = format!(
        "/api/workspace/v1/{WS}/collab/{}/web-update",
        awareness_id()
    );
    server
        .mock_async(|when, then| {
            when.method(POST).path(path);
            then.status(400)
                .json_body(json!({"code": 1012, "message": "no such luck"}));
        })
        .await
}

async fn mock_reading_your_reminders(server: &MockServer, doc: &Doc) {
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/user/profile");
            then.status(200).json_body(ok(json!({"uuid": USER})));
        })
        .await;
    let bytes = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    let id = awareness_id();
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{id}"))
                .query_param("collab_type", "5");
            then.status(200)
                .json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
}

fn reminders_after(doc: &Doc, pushed: &Bodies) -> Vec<Value> {
    for body in pushed.lock().expect("lock").iter() {
        assert_eq!(body["collab_type"], 5);
        let update: Vec<u8> = serde_json::from_value(body["doc_state"].clone()).expect("bytes");
        doc.transact_mut()
            .apply_update(Update::decode_v1(&update).expect("an update"))
            .expect("applied");
    }
    appf_core::reminders::all_reminders(doc)
}

fn row_collab(cells: &[(&str, Value)]) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let row = root.insert(&mut txn, "data", MapPrelim::default());
        row.insert(&mut txn, "id", ROW);
        row.insert(&mut txn, "database_id", DB);
        let map = row.insert(&mut txn, "cells", MapPrelim::default());
        for (field_id, entries) in cells {
            let cell = map.insert(&mut txn, *field_id, MapPrelim::default());
            for (key, value) in entries.as_object().expect("entries") {
                let any: Any = serde_json::from_value(value.clone()).expect("an any");
                cell.insert(&mut txn, key.as_str(), In::from(any));
            }
        }
    }
    doc
}

async fn mock_row_collab(server: &MockServer, doc: &Doc) {
    let bytes = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}"))
                .query_param("collab_type", "4");
            then.status(200)
                .json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
}

type Bodies = Arc<Mutex<Vec<Value>>>;

async fn mock_keeping_bodies<'a>(
    server: &'a MockServer,
    method: httpmock::Method,
    path: String,
    answer: Value,
) -> (Mock<'a>, Bodies) {
    let bodies: Bodies = Arc::new(Mutex::new(Vec::new()));
    let keep = bodies.clone();
    let mock = server
        .mock_async(move |when, then| {
            when.method(method).path(path).is_true(move |req| {
                if let Ok(body) = serde_json::from_slice::<Value>(req.body().as_ref()) {
                    keep.lock().expect("lock").push(body);
                }
                true
            });
            then.status(200).json_body(ok(answer));
        })
        .await;
    (mock, bodies)
}

async fn mock_row_write(server: &MockServer, method: httpmock::Method) -> (Mock<'_>, Bodies) {
    let path = format!("/api/workspace/{WS}/database/{DB}/row");
    mock_keeping_bodies(server, method, path, json!(ROW)).await
}

async fn mock_web_update(server: &MockServer) -> (Mock<'_>, Bodies) {
    let path = format!("/api/workspace/v1/{WS}/collab/{ROW}/web-update");
    mock_keeping_bodies(server, POST, path, Value::Null).await
}

fn only(bodies: &Bodies) -> Value {
    let bodies = bodies.lock().expect("lock");
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    bodies[0].clone()
}

fn cell_after(doc: &Doc, pushed: &Value, field_id: &str) -> Value {
    assert_eq!(pushed["collab_type"], 4);
    let update: Vec<u8> = serde_json::from_value(pushed["doc_state"].clone()).expect("bytes");
    doc.transact_mut()
        .apply_update(Update::decode_v1(&update).expect("an update"))
        .expect("applied");
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let Some(Out::YMap(row)) = root.get(&txn, "data") else {
        panic!("no row");
    };
    let Some(Out::YMap(cells)) = row.get(&txn, "cells") else {
        panic!("no cells");
    };
    let Some(Out::YMap(cell)) = cells.get(&txn, field_id) else {
        return Value::Null;
    };
    cell.iter(&txn)
        .map(|(key, out)| match out {
            Out::Any(any) => (key.to_string(), serde_json::to_value(&any).expect("json")),
            other => panic!("unknown value: {other:?}"),
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

fn without_stamps(mut cell: Value) -> Value {
    let map = cell.as_object_mut().expect("a cell");
    map.remove("created_at").expect("created_at");
    map.remove("last_modified").expect("last_modified");
    cell
}

fn tasks_of(cell: &Value) -> Vec<(String, bool)> {
    let data: Value = serde_json::from_str(cell["data"].as_str().expect("text")).expect("json");
    let ticked = data["selected_option_ids"].as_array().expect("ids");
    data["options"]
        .as_array()
        .expect("options")
        .iter()
        .map(|task| {
            assert_eq!(task["id"].as_str().expect("an id").len(), 6);
            (
                task["name"].as_str().expect("a name").to_string(),
                ticked.contains(&task["id"]),
            )
        })
        .collect()
}

async fn cell_after_set(start: &[(&str, Value)], cell: &str, field_id: &str) -> Value {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_your_reminders(&server, &your_reminders(&[])).await;
    let doc = row_collab(start);
    mock_row_collab(&server, &doc).await;
    let (_, pushed) = mock_web_update(&server).await;
    exec(&server, &["set", DB, ROW, "--cell", cell])
        .await
        .unwrap();
    cell_after(&doc, &only(&pushed), field_id)
}

#[tokio::test]
async fn a_day_that_does_not_exist_is_refused_by_every_row_command_before_any_write() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_your_reminders(&server, &your_reminders(&[])).await;
    mock_row_collab(&server, &row_collab(&[])).await;
    let (post, _) = mock_row_write(&server, POST).await;
    let (put, _) = mock_row_write(&server, PUT).await;
    let (update, _) = mock_web_update(&server).await;
    for command in [
        vec!["add", DB],
        vec!["upsert", DB, "--key", "k1"],
        vec!["set", DB, ROW],
    ] {
        for value in [
            "2025-02-30",
            "2025-02-29T10:00",
            "2025-04-31+08:00",
            "2025-04-06T24:00",
            r#"{"start":"2025-04-06","end":"2025-04-31"}"#,
        ] {
            let cell = format!("Due={value}");
            let mut args = command.clone();
            args.extend(["--cell", "Name=a", "--cell", &cell]);
            let err = exec(&server, &args).await.expect_err("refused").to_string();
            assert!(err.contains("not an ISO 8601 date"), "{value}: {err}");
        }
    }
    assert_eq!(
        post.calls_async().await + put.calls_async().await + update.calls_async().await,
        0
    );
}

#[tokio::test]
async fn a_bad_number_is_refused_by_every_row_command_before_any_write() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_row_collab(
        &server,
        &row_collab(&[("f2", json!({"data": "7", "field_type": 1}))]),
    )
    .await;
    let (post, _) = mock_row_write(&server, POST).await;
    let (put, _) = mock_row_write(&server, PUT).await;
    let (update, _) = mock_web_update(&server).await;
    for command in [
        vec!["add", DB],
        vec!["upsert", DB, "--key", "k1"],
        vec!["set", DB, ROW],
    ] {
        let mut args = command.clone();
        args.extend(["--cell", "N=abc"]);
        let err = exec(&server, &args).await.expect_err("refused").to_string();
        assert!(
            err.contains(
                "Field \"N\" is a number: use digits such as 42, -3.5 or 1.5e3, with no currency sign, \
                 percent sign or thousands separator, not \"abc\"."
            ),
            "{err}"
        );
    }
    assert_eq!(
        post.calls_async().await + put.calls_async().await + update.calls_async().await,
        0
    );
}

#[tokio::test]
async fn an_empty_number_still_clears_the_cell() {
    let cell = cell_after_set(&[("f2", json!({"data": "7", "field_type": 1}))], "N=", "f2").await;
    assert_eq!(cell["data"], "");
}

fn due_with_range_and_reminder() -> Value {
    json!({
        "data": "1790856000",
        "end_timestamp": "1791028800",
        "include_time": false,
        "is_range": true,
        "reminder_id": "reminder-1",
        "field_type": 2,
    })
}

#[tokio::test]
async fn set_shows_the_time_of_a_value_with_a_time_and_hides_it_for_a_date_alone() {
    let start = [("f3", due_with_range_and_reminder())];
    let timed = cell_after_set(&start, "Due=2026-12-24T10:00:00", "f3").await;
    assert_eq!(timed["data"], "1798106400");
    assert_eq!(timed["include_time"], true);
    assert_eq!(timed["reminder_id"], "reminder-1");
    let day = cell_after_set(&start, "Due=2026-12-24", "f3").await;
    assert_eq!(day["data"], "1798113600");
    assert_eq!(day["include_time"], false);
    assert_eq!(day["reminder_id"], "reminder-1");
}

#[tokio::test]
async fn set_with_an_empty_value_clears_a_date_and_its_end() {
    let cell = cell_after_set(&[("f3", due_with_range_and_reminder())], "Due=", "f3").await;
    assert_eq!(cell["data"], "");
    assert_eq!(cell["include_time"], false);
    assert_eq!(cell["is_range"], false);
    assert_eq!(cell["end_timestamp"], Value::Null);
    assert_eq!(cell["reminder_id"], "");
}

const EVENT: i64 = 1_798_106_400;

#[tokio::test]
async fn a_reminder_is_linked_in_the_cell_and_added_to_your_reminders() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let start = json!({"data": EVENT.to_string(), "include_time": true, "field_type": 2});
    let doc = row_collab(&[("f3", start)]);
    mock_row_collab(&server, &doc).await;
    let (_, pushed) = mock_web_update(&server).await;
    let yours = your_reminders(&[]);
    let (_, records) = mock_your_reminders(&server, &yours).await;
    exec(
        &server,
        &["set", VIEW, ROW, "--reminder", "Due=oneHourBefore"],
    )
    .await
    .unwrap();
    let cell = cell_after(&doc, &only(&pushed), "f3");
    let id = cell["reminder_id"].as_str().expect("an id").to_string();
    assert_eq!((id.len(), cell["data"].as_str()), (21, Some("1798106400")));
    let found = reminders_after(&yours, &records);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (
            &found[0]["id"],
            &found[0]["object_id"],
            &found[0]["scheduled_at"],
            &found[0]["meta"]["row_id"]
        ),
        (&json!(id), &json!(VIEW), &json!(EVENT - 3600), &json!(ROW))
    );
}

#[tokio::test]
async fn a_new_date_moves_your_reminder_and_keeps_its_id() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let start = json!({"data": EVENT.to_string(), "include_time": true, "reminder_id": "r1", "field_type": 2});
    let doc = row_collab(&[("f3", start)]);
    mock_row_collab(&server, &doc).await;
    let (_, pushed) = mock_web_update(&server).await;
    let yours = your_reminders(&[("r1", EVENT - 3600)]);
    let (_, records) = mock_your_reminders(&server, &yours).await;
    exec(
        &server,
        &["set", DB, ROW, "--cell", "Due=2026-12-26T10:00:00Z"],
    )
    .await
    .unwrap();
    assert_eq!(cell_after(&doc, &only(&pushed), "f3")["reminder_id"], "r1");
    let found = reminders_after(&yours, &records);
    assert_eq!(
        (&found[0]["id"], &found[0]["scheduled_at"]),
        (&json!("r1"), &json!(EVENT + 2 * 86_400 - 3600))
    );
}

#[tokio::test]
async fn none_removes_your_reminder_and_unlinks_the_cell() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let start = json!({"data": EVENT.to_string(), "include_time": true, "reminder_id": "r1", "field_type": 2});
    let doc = row_collab(&[("f3", start)]);
    mock_row_collab(&server, &doc).await;
    let (_, pushed) = mock_web_update(&server).await;
    let yours = your_reminders(&[("r1", EVENT - 3600), ("r2", EVENT)]);
    let (_, records) = mock_your_reminders(&server, &yours).await;
    exec(&server, &["set", DB, ROW, "--reminder", "Due=none"])
        .await
        .unwrap();
    let cell = cell_after(&doc, &only(&pushed), "f3");
    assert_eq!(
        (cell["reminder_id"].as_str(), cell["data"].as_str()),
        (Some(""), Some("1798106400"))
    );
    let ids: Vec<Value> = reminders_after(&yours, &records)
        .iter()
        .map(|found| found["id"].clone())
        .collect();
    assert_eq!(ids, [json!("r2")]);
}

#[tokio::test]
async fn a_new_date_whose_reminder_cannot_be_moved_leaves_the_row_unwritten() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let start = json!({"data": EVENT.to_string(), "include_time": true, "reminder_id": "r1", "field_type": 2});
    mock_row_collab(&server, &row_collab(&[("f3", start)])).await;
    let (row_update, _) = mock_web_update(&server).await;
    mock_failing_your_reminders(&server, &your_reminders(&[("r1", EVENT - 3600)])).await;
    let err = exec(
        &server,
        &["set", DB, ROW, "--cell", "Due=2026-12-26T10:00:00Z"],
    )
    .await
    .expect_err("not moved")
    .to_string();
    assert!(err.contains("no such luck"), "{err}");
    assert_eq!(row_update.calls_async().await, 0);
}

#[tokio::test]
async fn none_on_a_date_without_a_reminder_reads_no_reminders_and_writes_nothing() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let start = json!({"data": EVENT.to_string(), "include_time": true, "field_type": 2});
    mock_row_collab(&server, &row_collab(&[("f3", start)])).await;
    let (row_update, _) = mock_web_update(&server).await;
    exec(&server, &["set", DB, ROW, "--reminder", "Due=none"])
        .await
        .unwrap();
    assert_eq!(row_update.calls_async().await, 0);
}

#[tokio::test]
async fn add_says_the_row_and_its_cells_were_made_and_how_to_set_the_reminder_when_it_fails() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let doc = row_collab(&[]);
    mock_row_collab(&server, &doc).await;
    let (post, _) = mock_row_write(&server, POST).await;
    let (_, pushed) = mock_web_update(&server).await;
    mock_failing_your_reminders(&server, &your_reminders(&[])).await;
    let args = [
        "add",
        DB,
        "--cell",
        "Due=2026-12-24T10:00:00Z",
        "--reminder",
        "Due=oneHourBefore",
    ];
    let err = exec(&server, &args)
        .await
        .expect_err("half done")
        .to_string();
    assert_eq!(
        err,
        format!(
            "Row {ROW} was created with its cells, but your reminders were not set \
             (no such luck (code 1012, HTTP 400)). Do not run `appf db row add` again: it would create a second row. \
             To set them, run:\n\
             appf db row set {DB} {ROW} --reminder 'Due=oneHourBefore' -w {WS}"
        )
    );
    assert_eq!(post.calls_async().await, 1);
    let cell = cell_after(&doc, &only(&pushed), "f3");
    assert_eq!(cell["data"], "1798106400");
}

#[tokio::test]
async fn set_gives_the_reminder_command_when_the_row_is_written_but_the_reminder_is_not() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let start = json!({"data": EVENT.to_string(), "include_time": true, "field_type": 2});
    mock_row_collab(&server, &row_collab(&[("f3", start)])).await;
    mock_web_update(&server).await;
    mock_failing_your_reminders(&server, &your_reminders(&[])).await;
    let err = exec(
        &server,
        &["set", DB, ROW, "--reminder", "Due=oneHourBefore"],
    )
    .await
    .expect_err("half done")
    .to_string();
    assert_eq!(
        err,
        format!(
            "Row {ROW} and its cells were written, but your reminders were not set \
             (no such luck (code 1012, HTTP 400)). To set them, run:\n\
             appf db row set {DB} {ROW} --reminder 'Due=oneHourBefore' -w {WS}"
        )
    );
}

#[tokio::test]
async fn a_reminder_on_a_new_row_without_its_date_makes_no_row() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let (post, _) = mock_row_write(&server, POST).await;
    for (cells, reason) in [
        (vec!["--cell", "Name=x"], "has no date"),
        (vec!["--cell", "Due=2026-12-24"], "needs a time"),
    ] {
        let mut args = vec!["add", DB, "--reminder", "Due=oneHourBefore"];
        args.extend(cells);
        let err = exec(&server, &args).await.expect_err("refused").to_string();
        assert!(err.contains(reason), "{err}");
    }
    assert_eq!(post.calls_async().await, 0);
}

async fn written_by_a_new_row(
    command: &[&str],
    method: httpmock::Method,
    cells: &[&str],
) -> (Value, Value, Doc) {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let doc = row_collab(&[]);
    mock_row_collab(&server, &doc).await;
    let (_, sent) = mock_row_write(&server, method).await;
    let (_, pushed) = mock_web_update(&server).await;
    let mut args = command.to_vec();
    for cell in cells {
        args.extend(["--cell", cell]);
    }
    exec(&server, &args).await.unwrap();
    (only(&sent)["cells"].clone(), only(&pushed), doc)
}

const TASKS: &str = r#"Tasks=["a", {"name": "b", "done": true}]"#;

#[tokio::test]
async fn add_and_upsert_store_the_checklist_that_set_stores() {
    let by_set = cell_after_set(&[], TASKS, "f4").await;
    for (command, method) in [
        (vec!["add", DB], POST),
        (vec!["upsert", DB, "--key", "k1"], PUT),
    ] {
        let (sent, pushed, doc) = written_by_a_new_row(&command, method, &["Name=x", TASKS]).await;
        assert_eq!(sent, json!({"Name": "x"}));
        let cell = cell_after(&doc, &pushed, "f4");
        assert_eq!(
            tasks_of(&cell),
            [("a".to_string(), false), ("b".to_string(), true)]
        );
        assert_eq!(tasks_of(&cell), tasks_of(&by_set));
        assert_eq!(cell["field_type"], by_set["field_type"]);
        assert_eq!(
            cell.as_object().expect("a cell").keys().collect::<Vec<_>>(),
            by_set
                .as_object()
                .expect("a cell")
                .keys()
                .collect::<Vec<_>>()
        );
    }
}

#[tokio::test]
async fn upsert_keeps_the_ids_of_tasks_the_row_has() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let data = json!({"options": [{"id": "task-b", "name": "b", "color": "Purple"}], "selected_option_ids": []});
    let doc = row_collab(&[("f4", json!({"data": data.to_string(), "field_type": 7}))]);
    mock_row_collab(&server, &doc).await;
    mock_row_write(&server, PUT).await;
    let (_, pushed) = mock_web_update(&server).await;
    exec(&server, &["upsert", DB, "--key", "k1", "--cell", TASKS])
        .await
        .unwrap();
    let cell = cell_after(&doc, &only(&pushed), "f4");
    let data: Value = serde_json::from_str(cell["data"].as_str().expect("text")).expect("json");
    assert_eq!(data["selected_option_ids"], json!(["task-b"]));
}

#[tokio::test]
async fn add_and_upsert_store_the_date_that_set_stores() {
    for cell in [
        "Due=2026-12-24T10:00:00",
        "Due=2026-12-24",
        r#"Due={"start": "2026-12-24", "end": "2026-12-26"}"#,
    ] {
        let by_set = without_stamps(cell_after_set(&[], cell, "f3").await);
        assert_eq!(by_set["include_time"], cell.contains("10:00"));
        for (command, method) in [
            (vec!["add", DB], POST),
            (vec!["upsert", DB, "--key", "k1"], PUT),
        ] {
            let (sent, pushed, doc) = written_by_a_new_row(&command, method, &[cell]).await;
            assert_eq!(sent, json!({}));
            assert_eq!(without_stamps(cell_after(&doc, &pushed, "f3")), by_set);
        }
    }
}

#[tokio::test]
async fn add_with_an_empty_date_creates_a_row_without_a_date() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let (_, sent) = mock_row_write(&server, POST).await;
    let (update, _) = mock_web_update(&server).await;
    exec(&server, &["add", DB, "--cell", "Name=x", "--cell", "Due="])
        .await
        .unwrap();
    assert_eq!(only(&sent)["cells"], json!({"Name": "x"}));
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn upsert_with_an_empty_date_clears_the_date_of_the_row() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let doc = row_collab(&[("f3", due_with_range_and_reminder())]);
    mock_row_collab(&server, &doc).await;
    mock_your_reminders(&server, &your_reminders(&[])).await;
    mock_row_write(&server, PUT).await;
    let (_, pushed) = mock_web_update(&server).await;
    exec(&server, &["upsert", DB, "--key", "k1", "--cell", "Due="])
        .await
        .unwrap();
    let cell = cell_after(&doc, &only(&pushed), "f3");
    assert_eq!(cell["data"], "");
    assert_eq!(cell["end_timestamp"], Value::Null);
}

#[tokio::test]
async fn the_last_value_of_a_field_given_twice_wins() {
    let (sent, pushed, doc) =
        written_by_a_new_row(&["add", DB], POST, &["N=1", "Tasks=a", "Tasks=b", "N=2"]).await;
    assert_eq!(sent, json!({"N": "2"}));
    assert_eq!(
        tasks_of(&cell_after(&doc, &pushed, "f4")),
        [("b".to_string(), false)]
    );
}

#[tokio::test]
async fn an_option_given_by_its_id_is_stored_as_set_stores_it() {
    let by_set = without_stamps(cell_after_set(&[], "Tags=o1,blue", "f5").await);
    assert_eq!(by_set["data"], "o1,o2");
    let (sent, pushed, doc) = written_by_a_new_row(&["add", DB], POST, &["Tags=o1,blue"]).await;
    assert_eq!(sent, json!({}));
    assert_eq!(without_stamps(cell_after(&doc, &pushed, "f5")), by_set);
}

#[tokio::test]
async fn cells_the_server_stores_itself_need_no_second_write() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let (_, sent) = mock_row_write(&server, POST).await;
    let (update, _) = mock_web_update(&server).await;
    let args = [
        "add",
        DB,
        "--cell",
        "Name=x",
        "--cell",
        "N=1.5e3",
        "--cell",
        "Tags=red,blue",
        "--cell",
        "Done=yes",
    ];
    exec(&server, &args).await.unwrap();
    assert_eq!(
        only(&sent)["cells"],
        json!({"Name": "x", "N": "1500", "Tags": ["red", "blue"], "Done": true})
    );
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn add_and_upsert_refuse_what_set_refuses_before_any_write() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_row_of_key(&server, ROW_OF_KEY_K1, false, &row_collab(&[])).await;
    let (post, _) = mock_row_write(&server, POST).await;
    let (put, _) = mock_row_write(&server, PUT).await;
    for (cell, reason) in [
        (
            "Due=soon",
            "Field \"Due\": not an ISO 8601 date/datetime: \"soon\". Nothing was written.",
        ),
        (
            r#"Tasks={"check": ["a"]}"#,
            "no checklist task \"a\" (tasks: ). Nothing was written.",
        ),
        (
            "Made=2026-12-24",
            "field type 9 is computed and cannot be set. Nothing was written.",
        ),
    ] {
        for command in [vec!["add", DB], vec!["upsert", DB, "--key", "k1"]] {
            let mut args = command.clone();
            args.extend(["--cell", cell]);
            let err = exec(&server, &args).await.expect_err("refused").to_string();
            assert!(err.ends_with(reason), "{err}");
        }
    }
    assert_eq!(post.calls_async().await + put.calls_async().await, 0);
}

async fn mock_failing_web_update(server: &MockServer) -> Mock<'_> {
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/web-update"));
            then.status(400)
                .json_body(json!({"code": 1012, "message": "no such luck"}));
        })
        .await
}

#[tokio::test]
async fn add_says_how_to_finish_when_the_cells_cannot_be_written_after_the_row() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_row_collab(&server, &row_collab(&[])).await;
    let (post, _) = mock_row_write(&server, POST).await;
    mock_failing_web_update(&server).await;
    let args = [
        "add",
        DB,
        "--cell",
        "Name=x",
        "--cell",
        "Tasks=a, it's b",
        "--cell",
        "Due=2026-12-24",
    ];
    let err = exec(&server, &args)
        .await
        .expect_err("half done")
        .to_string();
    assert_eq!(
        err,
        format!(
            "Row {ROW} was created, but these cells are not set: \"Tasks\", \"Due\" \
             (no such luck (code 1012, HTTP 400)). Do not run `appf db row add` again: it would create a second row. \
             To set the cells, run:\n\
             appf db row set {DB} {ROW} --cell 'Tasks=a, it'\\''s b' --cell 'Due=2026-12-24' -w {WS}"
        )
    );
    assert_eq!(post.calls_async().await, 1);
}

#[tokio::test]
async fn add_names_the_row_when_the_new_row_cannot_be_read() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_row_write(&server, POST).await;
    let err = exec(&server, &["add", DB, "--cell", "Tasks=a"])
        .await
        .expect_err("half done")
        .to_string();
    assert!(
        err.starts_with(&format!(
            "Row {ROW} was created, but these cells are not set: \"Tasks\""
        )),
        "{err}"
    );
    assert!(
        err.ends_with(&format!(
            "appf db row set {DB} {ROW} --cell 'Tasks=a' -w {WS}"
        )),
        "{err}"
    );
}

#[tokio::test]
async fn upsert_says_how_to_finish_when_the_cells_cannot_be_written_after_the_row() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_row_collab(&server, &row_collab(&[])).await;
    mock_row_write(&server, PUT).await;
    mock_failing_web_update(&server).await;
    let err = exec(&server, &["upsert", DB, "--key", "k1", "--cell", "Tasks=a"])
        .await
        .expect_err("half done");
    assert_eq!(
        err.to_string(),
        format!(
            "Row {ROW} was written, but these cells are not set: \"Tasks\" (no such luck (code 1012, HTTP 400)). \
             Run the same command again, which writes to the same row, or set the cells with:\n\
             appf db row set {DB} {ROW} --cell 'Tasks=a' -w {WS}"
        )
    );
}

async fn mock_row_of_key(server: &MockServer, row_id: &str, exists: bool, doc: &Doc) -> Bodies {
    let found = if exists {
        json!([{"id": row_id, "cells": {}}])
    } else {
        json!([])
    };
    let wanted = row_id.to_string();
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"))
                .query_param("ids", wanted);
            then.status(200).json_body(ok(found));
        })
        .await;
    let bytes = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    let collab = format!("/api/workspace/v1/{WS}/collab/{row_id}");
    let read = collab.clone();
    server
        .mock_async(move |when, then| {
            when.method(GET).path(read);
            then.status(200)
                .json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
    mock_keeping_bodies(server, POST, format!("{collab}/web-update"), Value::Null)
        .await
        .1
}

fn tasks_a_and_b() -> Value {
    let data = json!({
        "options": [
            {"id": "task-a", "name": "a", "color": "Purple"},
            {"id": "task-b", "name": "b", "color": "Purple"}
        ],
        "selected_option_ids": ["task-b"]
    });
    json!({"data": data.to_string(), "field_type": 7})
}

#[tokio::test]
async fn upsert_changes_the_tasks_the_row_of_the_key_has() {
    let keys = [
        (vec!["--key", "k1"], ROW_OF_KEY_K1),
        (vec!["--key", "k1", "--raw-key"], ROW_OF_RAW_KEY_K1),
    ];
    for (key_args, row_id) in keys {
        for (change, ids, ticked) in [
            (
                r#"Tasks={"check": ["a"]}"#,
                json!(["task-a", "task-b"]),
                json!(["task-b", "task-a"]),
            ),
            (
                r#"Tasks={"uncheck": ["b"]}"#,
                json!(["task-a", "task-b"]),
                json!([]),
            ),
            (r#"Tasks={"remove": ["b"]}"#, json!(["task-a"]), json!([])),
        ] {
            let server = MockServer::start_async().await;
            mock_database(&server).await;
            let doc = row_collab(&[("f4", tasks_a_and_b())]);
            let pushed = mock_row_of_key(&server, row_id, true, &doc).await;
            let path = format!("/api/workspace/{WS}/database/{DB}/row");
            mock_keeping_bodies(&server, PUT, path, json!(row_id)).await;
            let mut args = vec!["upsert", DB, "--cell", change];
            args.extend(&key_args);
            exec(&server, &args).await.unwrap();
            let cell = cell_after(&doc, &only(&pushed), "f4");
            let data: Value =
                serde_json::from_str(cell["data"].as_str().expect("text")).expect("json");
            let left: Vec<&Value> = data["options"]
                .as_array()
                .expect("tasks")
                .iter()
                .map(|t| &t["id"])
                .collect();
            assert_eq!(json!(left), ids, "{change}");
            assert_eq!(data["selected_option_ids"], ticked, "{change}");
        }
    }
}

#[tokio::test]
async fn upsert_refuses_a_change_of_a_task_that_does_not_exist_before_any_write() {
    for (exists, tasks) in [(true, r#""a", "b""#), (false, "")] {
        let server = MockServer::start_async().await;
        mock_database(&server).await;
        mock_row_of_key(
            &server,
            ROW_OF_KEY_K1,
            exists,
            &row_collab(&[("f4", tasks_a_and_b())]),
        )
        .await;
        let (put, _) = mock_row_write(&server, PUT).await;
        let args = [
            "upsert",
            DB,
            "--key",
            "k1",
            "--cell",
            r#"Tasks={"check": ["z"]}"#,
        ];
        let err = exec(&server, &args).await.expect_err("refused").to_string();
        let reason = format!("no checklist task \"z\" (tasks: {tasks}). Nothing was written.");
        assert!(err.ends_with(&reason), "{err}");
        assert_eq!(put.calls_async().await, 0);
    }
}

#[tokio::test]
async fn no_file_is_uploaded_when_another_cell_of_the_command_has_a_value_its_field_refuses() {
    let folder = tempfile::tempdir().expect("a folder");
    let photo = folder.path().join("photo.png");
    std::fs::write(&photo, "a photo").expect("written");
    let files = format!("Files={}", photo.display());
    for command in [
        vec!["add", DB],
        vec!["upsert", DB, "--key", "k1"],
        vec!["set", DB, ROW],
    ] {
        let server = MockServer::start_async().await;
        mock_database(&server).await;
        let upload = server
            .mock_async(|when, then| {
                when.method(PUT).path_includes("/api/file_storage/");
                then.status(200).json_body(ok(json!({"file_id": "abc123"})));
            })
            .await;
        let mut args = command.clone();
        args.extend(["--cell", &files, "--cell", "N=many"]);
        let err = exec(&server, &args).await.expect_err("refused").to_string();
        assert!(err.contains("\"N\""), "{command:?}: {err}");
        assert_eq!(upload.calls_async().await, 0, "{command:?}");
    }
}

#[tokio::test]
async fn no_file_is_uploaded_when_the_row_refuses_another_cell_of_the_command() {
    let folder = tempfile::tempdir().expect("a folder");
    let photo = folder.path().join("photo.png");
    std::fs::write(&photo, "a photo").expect("written");
    let files = format!("Files={}", photo.display());
    for (command, row_id) in [
        (vec!["set", DB, ROW], ROW),
        (vec!["upsert", DB, "--key", "k1"], ROW_OF_KEY_K1),
    ] {
        for refused in [
            &["--cell", "Tags=green"][..],
            &["--cell", "Due=no day"],
            &["--cell", r#"Tasks={"check": ["z"]}"#],
            &["--cell", "Tags=red", "--cell", "Tags=green"],
        ] {
            let server = MockServer::start_async().await;
            mock_database(&server).await;
            let doc = row_collab(&[("f4", tasks_a_and_b())]);
            let pushed = mock_row_of_key(&server, row_id, true, &doc).await;
            let (put, _) = mock_row_write(&server, PUT).await;
            let upload = server
                .mock_async(|when, then| {
                    when.method(PUT).path_includes("/api/file_storage/");
                    then.status(200).json_body(ok(json!({"file_id": "abc123"})));
                })
                .await;
            let args = [&command[..], &["--cell", &files], refused].concat();
            exec(&server, &args).await.expect_err("refused");
            assert_eq!(upload.calls_async().await, 0, "{args:?}");
            assert_eq!(put.calls_async().await, 0, "{args:?}");
            assert!(pushed.lock().expect("lock").is_empty(), "{args:?}");
        }
    }
}

#[tokio::test]
async fn set_does_not_upload_a_file_when_the_reminder_of_the_command_is_refused() {
    let folder = tempfile::tempdir().expect("a folder");
    let photo = folder.path().join("photo.png");
    std::fs::write(&photo, "a photo").expect("written");
    let files = format!("Files={}", photo.display());
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_row_collab(&server, &row_collab(&[])).await;
    let upload = server
        .mock_async(|when, then| {
            when.method(PUT).path_includes("/api/file_storage/");
            then.status(200).json_body(ok(json!({"file_id": "abc123"})));
        })
        .await;
    let args = [
        "set",
        DB,
        ROW,
        "--cell",
        &files,
        "--reminder",
        "Due=oneDayBefore",
    ];
    exec(&server, &args).await.expect_err("refused");
    assert_eq!(upload.calls_async().await, 0);
}

#[tokio::test]
async fn a_local_file_of_a_media_cell_is_uploaded_under_the_view_the_command_names() {
    let folder = tempfile::tempdir().expect("a folder");
    let photo = folder.path().join("photo.png");
    std::fs::write(&photo, "a photo").expect("written");
    let files = format!("Files={}", photo.display());
    for command in [
        vec!["add", VIEW],
        vec!["upsert", VIEW, "--key", "k1"],
        vec!["set", VIEW, ROW],
    ] {
        let server = MockServer::start_async().await;
        mock_database(&server).await;
        let upload = server
            .mock_async(|when, then| {
                when.method(PUT)
                    .path(format!("/api/file_storage/{WS}/v1/blob/{VIEW}"));
                then.status(200).json_body(ok(json!({"file_id": "abc123"})));
            })
            .await;
        mock_row_collab(&server, &row_collab(&[])).await;
        let mut args = command.clone();
        args.extend(["--cell", &files]);
        let _ = exec(&server, &args).await;
        assert_eq!(upload.calls_async().await, 1, "{command:?}");
    }
}
