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
            when.method(GET).path(format!("/api/workspace/{WS}/database"));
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
                {"id": "f7", "name": "Made", "field_type": "CreatedTime", "field_type_id": 9, "type_option": {}, "is_primary": false}
            ])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"))
                .query_param("ids", ROW);
            then.status(200).json_body(ok(json!([{"id": ROW, "cells": {"Name": "x"}}])));
        })
        .await;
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
    let bytes = doc.transact().encode_state_as_update_v1(&StateVector::default());
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}"))
                .query_param("collab_type", "4");
            then.status(200).json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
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

async fn cell_after_set(start: &[(&str, Value)], cell: &str, field_id: &str) -> Value {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let doc = row_collab(start);
    mock_row_collab(&server, &doc).await;
    let (_, pushed) = mock_web_update(&server).await;
    exec(&server, &["set", DB, ROW, "--cell", cell]).await.unwrap();
    cell_after(&doc, &only(&pushed), field_id)
}

#[tokio::test]
async fn a_bad_number_is_refused_by_every_row_command_before_any_write() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_row_collab(&server, &row_collab(&[("f2", json!({"data": "7", "field_type": 1}))])).await;
    let (post, _) = mock_row_write(&server, POST).await;
    let (put, _) = mock_row_write(&server, PUT).await;
    let (update, _) = mock_web_update(&server).await;
    for command in [vec!["add", DB], vec!["upsert", DB, "--key", "k1"], vec!["set", DB, ROW]] {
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
    assert_eq!(post.calls_async().await + put.calls_async().await + update.calls_async().await, 0);
}

#[tokio::test]
async fn an_empty_number_still_clears_the_cell() {
    let cell = cell_after_set(&[("f2", json!({"data": "7", "field_type": 1}))], "N=", "f2").await;
    assert_eq!(cell["data"], "");
}

fn due_with_range_and_reminder() -> Value {
    json!({
        "data": "1790812800",
        "end_timestamp": "1790985600",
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
    assert_eq!(day["data"], "1798070400");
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
}
