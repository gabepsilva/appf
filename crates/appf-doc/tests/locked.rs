use appf_core::{AppFlowyClient, Ctx};
use appf_doc::ops;
use httpmock::prelude::*;
use serde_json::json;
use yrs::types::text::TextPrelim;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, Transact};

mod common;
use common::*;

const RESTORED: &str = "01a28486-1700-7e40-9b96-76b8d3d6847b";

fn one_paragraph() -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let children = meta.insert(&mut txn, "children_map", empty_map());
    let texts = meta.insert(&mut txn, "text_map", empty_map());
    for (id, ty, parent, kids, text) in [
        ("page", "page", "", "page", None),
        ("p1", "paragraph", "page", "k1", Some("tp1")),
    ] {
        blocks.insert(
            &mut txn,
            id,
            MapPrelim::from_iter(vec![
                ("id", In::from(id)),
                ("ty", In::from(ty)),
                ("parent", In::from(parent)),
                ("children", In::from(kids)),
                ("data", In::from("{}")),
                ("external_id", text.map_or(In::Any(Any::Null), In::from)),
                (
                    "external_type",
                    text.map_or(In::Any(Any::Null), |_| In::from("text")),
                ),
            ]),
        );
    }
    texts.insert(&mut txn, "tp1", TextPrelim::new("Kept"));
    children.insert(&mut txn, "page", ArrayPrelim::from(vec![In::from("p1")]));
    children.insert(&mut txn, "k1", ArrayPrelim::from(Vec::<In>::new()));
    drop(txn);
    doc
}

async fn ctx_with_lock(server: &MockServer, locked: bool) -> Ctx {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/view/{DOC}"))
                .query_param("depth", "0");
            then.status(200).json_body(ok(
                json!({"view_id": DOC, "layout": 0, "is_locked": locked}),
            ));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

#[tokio::test]
async fn a_locked_page_refuses_an_append_before_anything_is_sent() {
    let server = MockServer::start_async().await;
    let ctx = ctx_with_lock(&server, true).await;
    let append = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/page-view/{DOC}/append-block"));
            then.status(200).json_body(ok(json!(null)));
        })
        .await;
    let refused = ops::append(&ctx, DOC, "new line").await.unwrap_err();
    assert!(refused.to_string().contains("is locked"), "{refused}");
    assert!(
        refused.to_string().contains("appf page unlock"),
        "{refused}"
    );
    append.assert_calls_async(0).await;
}

#[tokio::test]
async fn a_locked_page_refuses_a_block_change_and_pushes_nothing() {
    let server = MockServer::start_async().await;
    let ctx = ctx_with_lock(&server, true).await;
    mock_collab_get(&server, &one_paragraph()).await;
    let bodies = mock_web_update(&server).await;
    let refused = ops::remove(&ctx, DOC, &["p1".to_string()])
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("is locked"), "{refused}");
    assert!(bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_change_to_a_restored_page_names_the_version_the_server_gave() {
    let server = MockServer::start_async().await;
    let ctx = ctx_with_lock(&server, false).await;
    let bytes = full_state(&one_paragraph());
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DOC}"))
                .query_param("collab_type", "0");
            then.status(200).json_body(ok(json!({
                "doc_state": bytes, "state_vector": [], "collab_version": RESTORED,
            })));
        })
        .await;
    let bodies = mock_web_update(&server).await;
    ops::remove(&ctx, DOC, &["p1".to_string()]).await.unwrap();
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["version"], json!(RESTORED));
}

#[tokio::test]
async fn a_change_to_a_page_never_restored_sends_no_version() {
    let server = MockServer::start_async().await;
    let ctx = ctx_with_lock(&server, false).await;
    mock_collab_get(&server, &one_paragraph()).await;
    let bodies = mock_web_update(&server).await;
    ops::remove(&ctx, DOC, &["p1".to_string()]).await.unwrap();
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].get("version").is_none(), "{}", bodies[0]);
}
