#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use appf_core::collab::{decode_document, Document};
use appf_core::{AppFlowyClient, Ctx};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::updates::decoder::Decode;
use yrs::{Doc, In, MapPrelim, ReadTxn, StateVector, Transact, Update};

pub const WS: &str = "11111111-1111-1111-1111-111111111111";
pub const DOC: &str = "22222222-2222-2222-2222-222222222222";

pub const FIRST: &str = "m99g_Tfhwo";

pub fn empty_map() -> MapPrelim {
    MapPrelim::from_iter(Vec::<(&str, In)>::new())
}

pub fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

pub fn decoded(doc: &Doc) -> Document {
    decode_document(&full_state(doc)).expect("decode")
}

pub fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

pub async fn ctx_for(server: &MockServer) -> Ctx {
    mock_pages_unlocked(server).await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

pub async fn mock_pages_unlocked(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path_matches(format!("^/api/workspace/{WS}/view/[^/]+$"))
                .query_param("depth", "0");
            then.status(200)
                .json_body(ok(json!({"is_locked": false, "layout": 0})));
        })
        .await;
}

pub async fn mock_collab_get(server: &MockServer, doc: &Doc) {
    let bytes = full_state(doc);
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}"))
                .query_param("collab_type", "0");
            then.status(200)
                .json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
}

pub async fn mock_web_update(server: &MockServer) -> Arc<Mutex<Vec<Value>>> {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let keep = bodies.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}/web-update"))
                .is_true(move |req| {
                    if let Ok(v) = serde_json::from_slice::<Value>(req.body().as_ref()) {
                        keep.lock().unwrap().push(v);
                    }
                    true
                });
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    bodies
}

pub fn apply_pushed(original: &Doc, body: &Value) -> Doc {
    assert_eq!(body["collab_type"], 0);
    let bytes: Vec<u8> = body["doc_state"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_u64().unwrap() as u8)
        .collect();
    let copy = Doc::new();
    let mut txn = copy.transact_mut();
    txn.apply_update(Update::decode_v1(&full_state(original)).unwrap())
        .unwrap();
    txn.apply_update(Update::decode_v1(&bytes).unwrap())
        .unwrap();
    drop(txn);
    copy
}
