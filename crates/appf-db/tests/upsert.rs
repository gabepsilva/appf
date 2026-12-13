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
    Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, Out, ReadTxn, StateVector, Transact, Update,
};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const DB: &str = "a0000002-0000-4000-8000-000000000002";
const VIEW: &str = "a0000003-0000-4000-8000-000000000003";
const K1_SENT: &str = "k1\u{1f}86";
const K1_ROW: &str = "9a403098-445c-4b4f-a936-2fc7c64dc738";
const K1_OLD_ROW: &str = "23a5c7ae-d371-ee8d-e39a-1fd7542f5091";
const PLAIN_KEY_ROW: &str = "d8682a6e-cbb2-48c8-b2af-43c772ed5316";
const OTHER_ROW: &str = "9f0c2c5e-7a55-4f0c-9d3b-5c1e8a2b7d10";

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
    let mut line = vec!["appf", "db", "row", "upsert", DB];
    line.extend(args);
    let cli = Cli::try_parse_from(line).expect("parse");
    run(ctx, cli.cmd).await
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
                {"id": "f1", "name": "Name", "field_type": "RichText", "field_type_id": 0, "type_option": {}, "is_primary": true}
            ])));
        })
        .await;
}

async fn mock_put<'a>(server: &'a MockServer, body: Value, row_id: &'static str) -> Mock<'a> {
    server
        .mock_async(move |when, then| {
            when.method(PUT)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"))
                .json_body(body);
            then.status(200).json_body(ok(json!(row_id)));
        })
        .await
}

fn row_order(id: &str, deleted: bool) -> In {
    let mut entry = json!({"id": id, "height": 30});
    if deleted {
        entry["is_deleted"] = json!(true);
    }
    In::from(serde_json::from_value::<Any>(entry).expect("an any"))
}

fn database_collab(rows: &[(&str, bool)]) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let database = root.insert(&mut txn, "database", MapPrelim::default());
        let views = database.insert(&mut txn, "views", MapPrelim::default());
        for view in ["V1", "V2"] {
            let view = views.insert(&mut txn, view, MapPrelim::default());
            let orders = view.insert(&mut txn, "row_orders", ArrayPrelim::default());
            for (id, deleted) in rows {
                orders.push_back(&mut txn, row_order(id, *deleted));
            }
        }
    }
    doc
}

async fn mock_collab(server: &MockServer, doc: &Doc) {
    let bytes = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DB}"))
                .query_param("collab_type", "1");
            then.status(200)
                .json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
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

fn apply_pushed(doc: &Doc, body: &Value) {
    let pushed: Vec<u8> = body["doc_state"]
        .as_array()
        .expect("bytes")
        .iter()
        .map(|b| b.as_u64().expect("a byte") as u8)
        .collect();
    let mut txn = doc.transact_mut();
    txn.apply_update(Update::decode_v1(&pushed).expect("an update"))
        .expect("applied");
}

fn row_orders(doc: &Doc) -> Vec<Vec<Value>> {
    let root = doc.get_or_insert_map("data");
    let txn = doc.transact();
    let Some(Out::YMap(database)) = root.get(&txn, "database") else {
        panic!("no database");
    };
    let Some(Out::YMap(views)) = database.get(&txn, "views") else {
        panic!("no views");
    };
    let mut names: Vec<String> = views.keys(&txn).map(str::to_string).collect();
    names.sort();
    names
        .iter()
        .map(|name| {
            let Some(Out::YMap(view)) = views.get(&txn, name) else {
                panic!("no view");
            };
            let Some(Out::YArray(orders)) = view.get(&txn, "row_orders") else {
                panic!("no row orders");
            };
            orders
                .iter(&txn)
                .map(|out| match out {
                    Out::Any(any) => serde_json::to_value(&any).expect("json"),
                    other => panic!("unknown row order: {other:?}"),
                })
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn a_key_whose_plain_row_id_the_web_app_cannot_show_is_sent_with_a_fixed_suffix() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_collab(&server, &database_collab(&[(K1_ROW, false)])).await;
    let put = mock_put(
        &server,
        json!({"pre_hash": K1_SENT, "cells": {"Name": "x"}}),
        K1_ROW,
    )
    .await;
    let c = ctx(&server).await;
    exec(&c, &["--key", "k1", "--cell", "Name=x"])
        .await
        .unwrap();
    put.assert_async().await;
}

#[tokio::test]
async fn the_same_key_twice_addresses_the_same_row_both_times() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_collab(&server, &database_collab(&[(K1_ROW, false)])).await;
    let first = mock_put(
        &server,
        json!({"pre_hash": K1_SENT, "cells": {"Name": "x"}}),
        K1_ROW,
    )
    .await;
    let second = mock_put(
        &server,
        json!({"pre_hash": K1_SENT, "cells": {"Name": "y"}}),
        K1_ROW,
    )
    .await;
    let c = ctx(&server).await;
    exec(&c, &["--key", "k1", "--cell", "Name=x"])
        .await
        .unwrap();
    exec(&c, &["--key", "k1", "--cell", "Name=y"])
        .await
        .unwrap();
    first.assert_async().await;
    second.assert_async().await;
}

#[tokio::test]
async fn a_key_whose_plain_row_id_the_web_app_shows_is_sent_unchanged() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_collab(&server, &database_collab(&[(PLAIN_KEY_ROW, false)])).await;
    let put = mock_put(
        &server,
        json!({"pre_hash": "key-116", "cells": {}}),
        PLAIN_KEY_ROW,
    )
    .await;
    let c = ctx(&server).await;
    exec(&c, &["--key", "key-116"]).await.unwrap();
    put.assert_async().await;
}

#[tokio::test]
async fn raw_key_sends_the_key_unchanged() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_collab(&server, &database_collab(&[(K1_OLD_ROW, false)])).await;
    let put = mock_put(
        &server,
        json!({"pre_hash": "k1", "cells": {"Name": "x"}}),
        K1_OLD_ROW,
    )
    .await;
    let c = ctx(&server).await;
    exec(&c, &["--key", "k1", "--raw-key", "--cell", "Name=x"])
        .await
        .unwrap();
    put.assert_async().await;
}

#[tokio::test]
async fn upsert_of_a_row_the_views_show_changes_no_view() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_collab(
        &server,
        &database_collab(&[(OTHER_ROW, true), (K1_ROW, false)]),
    )
    .await;
    mock_put(&server, json!({"pre_hash": K1_SENT, "cells": {}}), K1_ROW).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["--key", "k1"]).await.unwrap();
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn upsert_of_a_row_deleted_earlier_shows_it_again_in_every_view() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let original = database_collab(&[(OTHER_ROW, true), (K1_ROW, true)]);
    mock_collab(&server, &original).await;
    mock_put(&server, json!({"pre_hash": K1_SENT, "cells": {}}), K1_ROW).await;
    let (update, bodies) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["--key", "k1"]).await.unwrap();
    assert_eq!(update.calls_async().await, 1);
    let bodies = bodies.lock().expect("lock");
    let body = bodies.last().expect("a web-update");
    assert_eq!(body["collab_type"], 1);
    apply_pushed(&original, body);
    let expected = vec![
        json!({"id": OTHER_ROW, "height": 30, "is_deleted": true}),
        json!({"id": K1_ROW, "height": 30}),
    ];
    assert_eq!(row_orders(&original), vec![expected.clone(), expected]);
}

#[tokio::test]
async fn upsert_succeeds_when_the_views_cannot_be_read_afterwards() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let put = mock_put(&server, json!({"pre_hash": K1_SENT, "cells": {}}), K1_ROW).await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["--key", "k1"]).await.unwrap();
    put.assert_async().await;
    assert_eq!(update.calls_async().await, 0);
}

#[tokio::test]
async fn upsert_with_a_suffixed_key_looks_for_the_older_row_of_the_plain_key() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_collab(
        &server,
        &database_collab(&[(K1_OLD_ROW, false), (K1_ROW, false)]),
    )
    .await;
    mock_put(&server, json!({"pre_hash": K1_SENT, "cells": {}}), K1_ROW).await;
    let detail = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"))
                .query_param("ids", K1_OLD_ROW);
            then.status(200)
                .json_body(ok(json!([{"id": K1_OLD_ROW, "cells": {}}])));
        })
        .await;
    let (update, _) = mock_web_update(&server).await;
    let c = ctx(&server).await;
    exec(&c, &["--key", "k1"]).await.unwrap();
    detail.assert_async().await;
    assert_eq!(update.calls_async().await, 0);
}

async fn empty_raw_text(c: &Ctx) -> String {
    exec(c, &["--key", "", "--raw-key"])
        .await
        .expect_err("refused")
        .to_string()
}

#[tokio::test]
async fn a_key_that_is_empty_or_holds_the_suffix_mark_is_refused_before_any_write() {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    let put = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"));
            then.status(200).json_body(ok(json!(K1_ROW)));
        })
        .await;
    let c = ctx(&server).await;
    let marked = exec(&c, &["--key", "k1\u{1f}86"])
        .await
        .expect_err("refused");
    assert!(marked.to_string().contains("U+001F"), "{marked}");
    assert!(
        marked
            .to_string()
            .contains("Remove that character from the key."),
        "{marked}"
    );
    let empty = exec(&c, &["--key", ""]).await.expect_err("refused");
    assert!(empty.to_string().contains("must not be empty"), "{empty}");
    assert!(
        empty.to_string().contains("for example a ticket number"),
        "{empty}"
    );
    assert_eq!(empty.to_string(), empty_raw_text(&c).await);
    assert_eq!(put.calls_async().await, 0);
}

const RAW_NOTE: &str = "The web app may not show this row. Leave out --raw-key so that appf picks a key form that shows; that addresses a different row.";

async fn upsert_to_print(json: bool, args: &[&str], sent: &str, row_id: &'static str) {
    let server = MockServer::start_async().await;
    mock_database(&server).await;
    mock_collab(&server, &database_collab(&[(row_id, false)])).await;
    let put = mock_put(&server, json!({"pre_hash": sent, "cells": {}}), row_id).await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    exec(&Ctx::for_test(client, json, Some(WS.into())), args)
        .await
        .unwrap();
    put.assert_async().await;
}

#[tokio::test]
async fn raw_key_says_when_the_web_app_may_not_show_the_row() {
    if let Some(json) = printed::json_wanted() {
        upsert_to_print(json, &["--key", "k1", "--raw-key"], "k1", K1_OLD_ROW).await;
        return;
    }
    let name = "raw_key_says_when_the_web_app_may_not_show_the_row";
    let text = printed::run_again(name, false);
    assert!(
        text.stderr.contains(&format!("note: {RAW_NOTE}")),
        "{}",
        text.stderr
    );
    assert!(
        text.stdout.contains(&format!("Upserted row {K1_OLD_ROW}")),
        "{}",
        text.stdout
    );
    assert!(!text.stdout.contains("may not show"), "{}", text.stdout);
    assert_eq!(
        printed::run_again(name, true).json()["notes"],
        json!([RAW_NOTE])
    );
}

#[tokio::test]
async fn raw_key_says_nothing_when_the_web_app_shows_the_row() {
    if let Some(json) = printed::json_wanted() {
        upsert_to_print(
            json,
            &["--key", "key-116", "--raw-key"],
            "key-116",
            PLAIN_KEY_ROW,
        )
        .await;
        return;
    }
    let name = "raw_key_says_nothing_when_the_web_app_shows_the_row";
    let text = printed::run_again(name, false);
    assert!(!text.stderr.contains("note:"), "{}", text.stderr);
    assert_eq!(printed::run_again(name, true).json()["notes"], json!([]));
}

#[tokio::test]
async fn a_suffixed_key_is_reported_in_json_and_prints_no_note() {
    if let Some(json) = printed::json_wanted() {
        upsert_to_print(json, &["--key", "k1"], K1_SENT, K1_ROW).await;
        return;
    }
    let name = "a_suffixed_key_is_reported_in_json_and_prints_no_note";
    let text = printed::run_again(name, false);
    assert!(!text.stderr.contains("note:"), "{}", text.stderr);
    let answer = printed::run_again(name, true).json();
    assert_eq!(answer["pre_hash"], K1_SENT);
    assert_eq!(answer["notes"], json!([]));
}

#[test]
fn the_help_says_that_the_plain_key_reaches_a_different_row() {
    let help = Cli::try_parse_from(["appf", "db", "row", "upsert", "--help"])
        .err()
        .expect("help")
        .to_string();
    let words = help.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        words.contains("another program that sends the plain key reaches a different row"),
        "{help}"
    );
}
