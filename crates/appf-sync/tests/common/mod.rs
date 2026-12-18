#![allow(dead_code)]

use appf_core::local_file::{missing_hard_link_check_warning, CHECKS_HARD_LINKS};
use appf_core::{AppFlowyClient, Ctx};
use appf_sync::importer::ImportSummary;
use httpmock::MockServer;
use serde_json::{json, Value};
use yrs::{Array, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

pub async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("token".into())).await;
    Ctx::for_test(client, true, Some("ws".into()))
}

pub fn warnings_about_the_files(summary: &ImportSummary) -> Vec<&str> {
    assert_eq!(summary.warning_count, summary.warnings.len());
    let about_this_system = missing_hard_link_check_warning(CHECKS_HARD_LINKS);
    summary
        .warnings
        .iter()
        .map(String::as_str)
        .filter(|warning| Some(*warning) != about_this_system)
        .collect()
}

pub fn counted_answers(
    answers: Vec<serde_json::Value>,
) -> impl Fn(&httpmock::HttpMockRequest) -> httpmock::HttpMockResponse {
    let calls = std::sync::atomic::AtomicUsize::new(0);
    move |_| {
        let call = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        httpmock::HttpMockResponse::builder()
            .status(200)
            .header("content-type", "application/json")
            .body(ok(answers[call.min(answers.len() - 1)].clone()).to_string())
            .build()
    }
}

pub fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "", "data": data})
}

pub fn paragraph_update(text: &str) -> Vec<u8> {
    let doc = Doc::new();
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = data.insert(&mut txn, "document", MapPrelim::default());
    document.insert(&mut txn, "page_id", "root");
    let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
    let root = blocks.insert(&mut txn, "root", MapPrelim::default());
    root.insert(&mut txn, "ty", "page");
    root.insert(&mut txn, "data", "{}");
    root.insert(&mut txn, "children", "c_root");
    let paragraph = blocks.insert(&mut txn, "b0", MapPrelim::default());
    paragraph.insert(&mut txn, "ty", "paragraph");
    paragraph.insert(&mut txn, "data", "{}");
    paragraph.insert(&mut txn, "children", "c_b0");
    paragraph.insert(&mut txn, "external_id", "t_b0");
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let root_children = children.insert(&mut txn, "c_root", ArrayPrelim::default());
    root_children.push_back(&mut txn, "b0");
    children.insert(&mut txn, "c_b0", ArrayPrelim::default());
    let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
    text_map.insert(&mut txn, "t_b0", TextPrelim::new(text));
    drop(txn);
    let update = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    update
}
