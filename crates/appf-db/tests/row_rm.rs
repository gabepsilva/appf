mod printed;

use std::sync::{Arc, Mutex};

use appf_core::{AppFlowyClient, Ctx};
use appf_db::{run, Cmd};
use clap::Parser;
use httpmock::prelude::*;
use httpmock::Mock;
use serde_json::{json, Value};
use yrs::updates::decoder::Decode;
use yrs::{
    Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, StateVector, Transact,
    TransactionMut, Update,
};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const DB: &str = "a0000002-0000-4000-8000-000000000002";
const VIEW: &str = "a0000003-0000-4000-8000-000000000003";

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

async fn exec(ctx: &Ctx, args: &[&str]) -> appf_core::Result<()> {
    let mut line = vec!["appf", "db"];
    line.extend(args);
    let cli = Cli::try_parse_from(line).expect("parse");
    run(ctx, cli.cmd).await
}

fn ok(data: Value) -> Value {
    json!({"data": data, "code": 0, "message": "ok"})
}

fn fields_body() -> Value {
    json!([
        {"id": "F1", "name": "Name", "field_type": "RichText", "field_type_id": 0, "type_option": {}, "is_primary": true},
        {"id": "F2", "name": "Count", "field_type": "Number", "field_type_id": 1, "type_option": {}, "is_primary": false},
        {"id": "F3", "name": "Note", "field_type": "RichText", "field_type_id": 0, "type_option": {}, "is_primary": false}
    ])
}

async fn mock_database(server: &MockServer, fields: Value) {
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database"));
            then.status(200).json_body(ok(json!([
                {"id": DB, "views": [{"view_id": VIEW, "name": "Grid", "layout": 1}]}
            ])));
        })
        .await;
    server
        .mock_async(move |when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database/{DB}/fields"));
            then.status(200).json_body(ok(fields));
        })
        .await;
}

fn plain(value: Value) -> In {
    In::from(serde_json::from_value::<Any>(value).expect("an any"))
}

fn put_field(txn: &mut TransactionMut, fields: &MapRef, id: &str, name: &str, primary: bool) {
    let field = fields.insert(txn, id, MapPrelim::default());
    field.insert(txn, "id", id);
    field.insert(txn, "name", name);
    field.insert(txn, "is_primary", primary);
    field.insert(txn, "last_modified", In::from(Any::from(100i64)));
    let options = field.insert(txn, "type_option", MapPrelim::default());
    let option = options.insert(txn, "0", MapPrelim::default());
    option.insert(txn, "data", "");
}

fn put_rule(txn: &mut TransactionMut, view: &MapRef, list: &str, rules: &[(&str, &str)]) {
    let array = view.insert(txn, list, ArrayPrelim::default());
    for (id, field_id) in rules {
        let rule = array.push_back(txn, MapPrelim::default());
        rule.insert(txn, "id", *id);
        rule.insert(txn, "field_id", *field_id);
    }
}

fn database_collab() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        let fields = database.insert(&mut txn, "fields", MapPrelim::default());
        put_field(&mut txn, &fields, "F1", "Name", true);
        put_field(&mut txn, &fields, "F2", "Count", false);
        put_field(&mut txn, &fields, "F3", "Note", false);
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        for view in ["V1", "V2"] {
            let view = views.insert(&mut txn, view, MapPrelim::default());
            let orders = view.insert(&mut txn, "field_orders", ArrayPrelim::default());
            for field in ["F1", "F2", "F3"] {
                orders.push_back(&mut txn, plain(json!({"id": field})));
            }
            let settings = view.insert(&mut txn, "field_settings", MapPrelim::default());
            for field in ["F1", "F2", "F3"] {
                let setting = settings.insert(&mut txn, field, MapPrelim::default());
                setting.insert(&mut txn, "width", In::from(Any::from(150i64)));
            }
            put_rule(&mut txn, &view, "filters", &[("filter-1", "F2"), ("filter-2", "F3")]);
            put_rule(&mut txn, &view, "sorts", &[("sort-1", "F1"), ("sort-2", "F2")]);
            let rows = view.insert(&mut txn, "row_orders", ArrayPrelim::default());
            rows.push_back(&mut txn, plain(json!({"id": "R1", "height": 30})));
            rows.push_back(&mut txn, plain(json!({"id": "R2", "height": 30})));
        }
    }
    doc
}

async fn mock_collab(server: &MockServer, doc: &Doc) {
    let bytes = doc.transact().encode_state_as_update_v1(&StateVector::default());
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DB}"))
                .query_param("collab_type", "1");
            then.status(200).json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
}

type Bodies = Arc<Mutex<Vec<Value>>>;

async fn mock_web_update(server: &MockServer) -> (Mock<'_>, Bodies) {
    let bodies: Bodies = Arc::new(Mutex::new(Vec::new()));
    let keep = bodies.clone();
    let mock = server
        .mock_async(move |when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{DB}/web-update"))
                .is_true(move |req| {
                    if let Ok(body) = serde_json::from_slice::<Value>(req.body().as_ref()) {
                        keep.lock().expect("lock").push(body);
                    }
                    true
                });
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    (mock, bodies)
}

fn apply_pushed(doc: &Doc, bodies: &Bodies) {
    let bodies = bodies.lock().expect("lock");
    let body = bodies.last().expect("a web-update");
    assert_eq!(body["collab_type"], 1);
    let pushed: Vec<u8> = body["doc_state"]
        .as_array()
        .expect("bytes")
        .iter()
        .map(|b| b.as_u64().expect("a byte") as u8)
        .collect();
    let mut txn = doc.transact_mut();
    txn.apply_update(Update::decode_v1(&pushed).expect("an update")).expect("applied");
}

fn as_json(out: Out, txn: &impl ReadTxn) -> Value {
    match out {
        Out::Any(any) => serde_json::to_value(&any).expect("json"),
        Out::YMap(map) => Value::Object(
            map.iter(txn).map(|(key, value)| (key.to_string(), as_json(value, txn))).collect(),
        ),
        Out::YArray(array) => Value::Array(array.iter(txn).map(|value| as_json(value, txn)).collect()),
        other => panic!("unknown value: {other:?}"),
    }
}

fn stored(doc: &Doc) -> Value {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let database = root.get(&txn, "database").expect("a database");
    as_json(database, &txn)
}

fn ids(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .expect("a list")
        .iter()
        .map(|entry| entry[key].as_str().expect("an id").to_string())
        .collect()
}

fn keys(map: &Value) -> Vec<String> {
    let mut keys: Vec<String> = map.as_object().expect("a map").keys().cloned().collect();
    keys.sort();
    keys
}

async fn mock_rows(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200).json_body(ok(json!([
                {"id": "R1", "cells": {"Name": "first", "Count": 1}},
                {"id": "R2", "cells": {"Name": "second", "Count": 2}}
            ])));
        })
        .await;
}

#[tokio::test]
async fn row_rm_without_yes_fails_and_pushes_nothing() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_rows(&server).await;
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let err = exec(&c, &["row", "rm", DB, "R1", "R2"]).await.expect_err("refused");
    assert!(err.to_string().contains("Nothing was deleted"), "{err}");
    assert!(err.to_string().contains("--yes"), "{err}");
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn row_rm_with_yes_marks_the_row_deleted_in_every_view() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_rows(&server).await;
    let original = database_collab();
    mock_collab(&server, &original).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["row", "rm", DB, "R2", "--yes"]).await.unwrap();
    assert_eq!(update.calls_async().await, 1);
    apply_pushed(&original, &bodies);
    let database = stored(&original);
    for view in ["V1", "V2"] {
        let view = &database["views"][view];
        assert_eq!(
            view["row_orders"],
            json!([{"id": "R1", "height": 30}, {"id": "R2", "height": 30, "is_deleted": true}])
        );
        assert_eq!(ids(&view["field_orders"], "id"), ["F1", "F2", "F3"]);
        assert_eq!(keys(&view["field_settings"]), ["F1", "F2", "F3"]);
    }
    assert_eq!(keys(&database["fields"]), ["F1", "F2", "F3"]);
}

#[tokio::test]
async fn row_rm_of_a_row_the_database_does_not_have_fails_with_and_without_yes() {
    let server = MockServer::start_async().await;
    mock_database(&server, fields_body()).await;
    mock_rows(&server).await;
    mock_collab(&server, &database_collab()).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    let with = exec(&c, &["row", "rm", DB, "R1", "R9", "--yes"]).await.expect_err("refused");
    assert!(with.to_string().contains("Row R9 was not found"), "{with}");
    let without = exec(&c, &["row", "rm", DB, "R9"]).await.expect_err("refused");
    assert!(without.to_string().contains("Row R9 was not found"), "{without}");
    assert_eq!(update.calls_async().await, 0);
}

async fn refused_rm_to_print(json: bool) {
    let server = MockServer::start_async().await;
    let mut fields = fields_body();
    fields.as_array_mut().expect("fields").splice(
        1..1,
        [
            json!({"id": "F4", "name": "Done", "field_type": "Checkbox", "field_type_id": 5, "type_option": {}}),
            json!({"id": "F5", "name": "Ok", "field_type": "Checkbox", "field_type_id": 5, "type_option": {}}),
            json!({"id": "F6", "name": "Empty", "field_type": "Checklist", "field_type_id": 7, "type_option": {}}),
            json!({"id": "F7", "name": "Steps", "field_type": "Checklist", "field_type_id": 7, "type_option": {}}),
        ],
    );
    mock_database(&server, fields).await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200).json_body(ok(json!([
                {"id": "R1", "cells": {
                    "Name": "first", "Count": 1, "Done": false, "Ok": true, "Note": "false",
                    "Empty": {"options": [], "selected_option_ids": []}
                }},
                {"id": "R2", "cells": {
                    "Name": "second", "Count": 2, "Done": false, "Ok": "No",
                    "Steps": {"options": [{"id": "1", "name": "a", "color": "Purple"}], "selected_option_ids": ["1"]}
                }}
            ])));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    let c = Ctx::for_test(client, json, Some(WS.into()));
    exec(&c, &["row", "rm", DB, "R1", "R2"]).await.expect_err("refused");
}

#[tokio::test]
async fn row_rm_without_yes_shows_the_primary_cell_and_other_filled_cells() {
    if let Some(json) = printed::json_wanted() {
        refused_rm_to_print(json).await;
        return;
    }
    let name = "row_rm_without_yes_shows_the_primary_cell_and_other_filled_cells";
    let printed::Printed { stdout: text, stderr } = printed::run_again(name, false);
    assert!(!stderr.contains("note:"), "{stderr}");
    let line = |start: &str| {
        let line = text.lines().find(|line| line.starts_with(start)).expect("a line");
        line.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    assert_eq!(line("ROW"), "ROW Name OTHER CELLS");
    assert_eq!(line("R1"), "R1 first Ok: true; Count: 1; Note: false");
    assert_eq!(
        printed::run_again(name, true).json()["would_delete"][1],
        json!({"row_id": "R2", "primary_cell": "second", "other_cells": "Steps: [x] a; Count: 2"})
    );
}
