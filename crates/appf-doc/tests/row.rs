use std::sync::{Arc, Mutex};

use appf_core::{AppFlowyClient, Ctx};
use appf_doc::ops;
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::updates::decoder::Decode;
use yrs::{Any, Doc, In, Map, MapPrelim, Out, ReadTxn, StateVector, Transact, Update};

const WS: &str = "11111111-1111-1111-1111-111111111111";
const ROW: &str = "a0000009-0000-4000-8000-000000000009";
const ROW_DOC: &str = "4ea24bab-0bdd-5d29-a40a-9232816861de";
const DB: &str = "33333333-3333-3333-3333-333333333333";
const VIEW: &str = "44444444-4444-4444-4444-444444444444";

async fn ctx_for(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: serde_json::Value) -> serde_json::Value {
    json!({"code": 0, "data": data, "message": "ok"})
}

#[test]
fn the_row_document_id_matches_the_apps() {
    assert_eq!(ops::row_document_id(ROW).unwrap(), ROW_DOC);
    assert_eq!(
        ops::row_document_id("a000000c-0000-4000-8000-00000000000c").unwrap(),
        "9d10333f-3809-5b4a-813e-7eb19b0e605e"
    );
}

#[test]
fn only_a_full_row_id_is_a_row() {
    assert_eq!(ops::row_id_of(&format!("row:{ROW}")).unwrap(), Some(ROW));
    assert_eq!(ops::row_id_of("Space/Page").unwrap(), None);
    assert!(ops::row_id_of("row:first").is_err());
}

#[tokio::test]
async fn reading_a_row_asks_the_server_nothing() {
    let server = MockServer::start_async().await;
    let ctx = ctx_for(&server).await;
    let (id, name) = ops::resolve_doc(&ctx, WS, &format!("row:{ROW}")).await.unwrap();
    assert_eq!(id, ROW_DOC);
    assert_eq!(name, None);
}

#[tokio::test]
async fn writing_to_a_row_with_a_body_creates_nothing() {
    let server = MockServer::start_async().await;
    let exists = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/collab/{ROW_DOC}/collab-exists"));
            then.status(200).json_body(ok(json!({"exists": true})));
        })
        .await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST).path_includes("row-document");
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let (id, _) = ops::resolve_doc_for_write(&ctx, WS, &format!("row:{ROW}")).await.unwrap();
    assert_eq!(id, ROW_DOC);
    exists.assert_async().await;
    create.assert_calls_async(0).await;
}

#[tokio::test]
async fn writing_to_a_row_without_a_body_creates_it_first() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/collab/{ROW_DOC}/collab-exists"));
            then.status(200).json_body(ok(json!({"exists": false})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/json"))
                .query_param("collab_type", "4");
            then.status(200)
                .json_body(ok(json!({"collab": {"data": {"id": ROW, "database_id": DB}, "meta": {}}})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database"));
            then.status(200).json_body(ok(json!([
                {"id": "55555555-5555-5555-5555-555555555555", "views": [{"view_id": "x"}]},
                {"id": DB, "views": [{"view_id": VIEW, "name": "Grid"}]},
            ])));
        })
        .await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/v2/page-view/row-document"))
                .json_body_includes(
                    json!({
                        "database_id": DB,
                        "database_restore_id": "00000000-0000-0000-0000-000000000000",
                        "row_id": ROW,
                        "source_view_id": VIEW,
                        "contribution": {"kind": "default_schema", "schema_version": "v1"},
                    })
                    .to_string(),
                );
            then.status(200)
                .json_body(ok(json!({"outcome": "applied", "result": {"document_id": ROW_DOC}})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let (id, _) = ops::resolve_doc_for_write(&ctx, WS, &format!("row:{ROW}")).await.unwrap();
    assert_eq!(id, ROW_DOC);
    create.assert_async().await;
}

#[tokio::test]
async fn a_row_that_cannot_be_read_is_named_before_a_database_list_that_fails() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/collab/{ROW_DOC}/collab-exists"));
            then.status(200).json_body(ok(json!({"exists": false})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/json"));
            then.status(404).json_body(json!({"code": 1012, "message": "not found"}));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database"));
            then.status(403).json_body(json!({"code": 1013, "message": "not allowed"}));
        })
        .await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/v2/page-view/row-document"));
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let err = ops::resolve_doc_for_write(&ctx, WS, &format!("row:{ROW}"))
        .await
        .expect_err("the row cannot be read")
        .to_string();
    assert!(err.contains(&format!("Could not read row {ROW}")), "{err}");
    create.assert_calls_async(0).await;
}

#[tokio::test]
async fn a_database_list_that_fails_stops_the_row_body_from_being_created() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/collab/{ROW_DOC}/collab-exists"));
            then.status(200).json_body(ok(json!({"exists": false})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/json"));
            then.status(200)
                .json_body(ok(json!({"collab": {"data": {"id": ROW, "database_id": DB}, "meta": {}}})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/database"));
            then.status(403).json_body(json!({"code": 1013, "message": "not allowed"}));
        })
        .await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/v2/page-view/row-document"));
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let err = ops::resolve_doc_for_write(&ctx, WS, &format!("row:{ROW}"))
        .await
        .expect_err("the database list fails");
    assert_eq!(err.status(), Some(403), "{err}");
    create.assert_calls_async(0).await;
}

fn row_collab() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    root.insert(
        &mut txn,
        "data",
        MapPrelim::from_iter(vec![("id", In::from(ROW)), ("database_id", In::from(DB))]),
    );
    drop(txn);
    doc
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

#[tokio::test]
async fn a_write_to_a_row_marks_the_row_as_not_empty() {
    let server = MockServer::start_async().await;
    let original = row_collab();
    let bytes = full_state(&original);
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}"))
                .query_param("collab_type", "4");
            then.status(200)
                .json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let keep = bodies.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/web-update"))
                .is_true(move |req| {
                    if let Ok(v) = serde_json::from_slice::<Value>(req.body().as_ref()) {
                        keep.lock().unwrap().push(v);
                    }
                    true
                });
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let ctx = ctx_for(&server).await;
    ops::mark_row_body_filled(&ctx, WS, &format!("row:{ROW}")).await.unwrap();

    let bodies = bodies.lock().unwrap();
    let body = bodies.last().expect("a web-update");
    assert_eq!(body["collab_type"], 4);
    let pushed: Vec<u8> = body["doc_state"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_u64().unwrap() as u8)
        .collect();
    let mut txn = original.transact_mut();
    txn.apply_update(Update::decode_v1(&pushed).unwrap()).unwrap();
    drop(txn);
    let root = original.get_or_insert_map("data");
    let txn = original.transact();
    let Some(Out::YMap(meta)) = root.get(&txn, "meta") else {
        panic!("no meta map beside the row data");
    };
    let key = uuid::Uuid::new_v5(&uuid::Uuid::parse_str(ROW).unwrap(), b"is_document_empty").to_string();
    assert!(matches!(meta.get(&txn, &key), Some(Out::Any(Any::Bool(false)))));
    assert!(matches!(root.get(&txn, "data"), Some(Out::YMap(_))), "the row data is kept");
}

#[tokio::test]
async fn a_write_to_a_page_marks_nothing() {
    let server = MockServer::start_async().await;
    let ctx = ctx_for(&server).await;
    ops::mark_row_body_filled(&ctx, WS, "Space/Page").await.unwrap();
}
