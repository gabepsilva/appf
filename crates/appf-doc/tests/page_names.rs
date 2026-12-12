use appf_core::{AppFlowyClient, Ctx};
use appf_doc::ops;
use httpmock::prelude::*;
use httpmock::Mock;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::types::Attrs;
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Text, Transact};

const WS: &str = "11111111-1111-1111-1111-111111111111";
const DOC: &str = "22222222-2222-2222-2222-222222222222";
const ROW: &str = "a0000009-0000-4000-8000-000000000009";
const ROW_DOC: &str = "4ea24bab-0bdd-5d29-a40a-9232816861de";
const MENTIONED: &str = "33333333-3333-3333-3333-333333333333";
const CHILD: &str = "44444444-4444-4444-4444-444444444444";
const GRID: &str = "55555555-5555-5555-5555-555555555555";
const UNKNOWN: &str = "66666666-6666-6666-6666-666666666666";

const NAMED: &str = "[Roadmap](33333333-3333-3333-3333-333333333333)\n\n\
[Meeting](44444444-4444-4444-4444-444444444444)\n\n\
[Tasks](55555555-5555-5555-5555-555555555555)\n";

const GENERIC: &str = "[Page](33333333-3333-3333-3333-333333333333)\n\n\
[Sub-page](44444444-4444-4444-4444-444444444444)\n\n\
[Grid database](55555555-5555-5555-5555-555555555555)\n";

async fn ctx_for(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "data": data, "message": "ok"})
}

fn empty_map() -> MapPrelim {
    MapPrelim::from_iter(Vec::<(&str, In)>::new())
}

fn any_map(entries: &[(&str, Any)]) -> Any {
    Any::from(
        entries
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect::<std::collections::HashMap<_, _>>(),
    )
}

enum Piece {
    Mention(&'static str),
    Text(&'static str),
    Block(&'static str, Value),
}

fn document(pieces: &[Piece]) -> Doc {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let children = meta.insert(&mut txn, "children_map", empty_map());
    let texts = meta.insert(&mut txn, "text_map", empty_map());
    let ids: Vec<String> = (0..pieces.len()).map(|i| format!("b{i}")).collect();
    let add = |txn: &mut yrs::TransactionMut, id: &str, ty: &str, data: String, text: bool| {
        let external = |value: String| if text { In::from(value) } else { In::Any(Any::Null) };
        blocks.insert(
            txn,
            id,
            MapPrelim::from_iter(vec![
                ("id", In::from(id)),
                ("ty", In::from(ty)),
                ("parent", In::from("page")),
                ("children", In::from(format!("c{id}"))),
                ("data", In::from(data)),
                ("external_id", external(format!("t{id}"))),
                ("external_type", external("text".to_string())),
            ]),
        );
    };
    add(&mut txn, "page", "page", "{}".into(), false);
    for (id, piece) in ids.iter().zip(pieces) {
        match piece {
            Piece::Block(ty, data) => add(&mut txn, id, ty, data.to_string(), false),
            Piece::Text(value) => {
                add(&mut txn, id, "paragraph", "{}".into(), true);
                texts.insert(&mut txn, format!("t{id}"), TextPrelim::new(*value));
            }
            Piece::Mention(page_id) => {
                add(&mut txn, id, "paragraph", "{}".into(), true);
                let text = texts.insert(&mut txn, format!("t{id}"), TextPrelim::new(""));
                let mention = any_map(&[("type", "page".into()), ("page_id", (*page_id).into())]);
                let attributes = Attrs::from([("mention".into(), mention)]);
                text.insert_with_attributes(&mut txn, 0, "$", attributes);
            }
        }
        children.insert(&mut txn, format!("c{id}"), ArrayPrelim::from(Vec::<In>::new()));
    }
    let order: Vec<In> = ids.iter().map(|id| In::from(id.as_str())).collect();
    children.insert(&mut txn, "cpage", ArrayPrelim::from(order.clone()));
    children.insert(&mut txn, "page", ArrayPrelim::from(order));
    drop(txn);
    doc
}

fn three_references() -> Doc {
    document(&[
        Piece::Mention(MENTIONED),
        Piece::Block("sub_page", json!({"view_id": CHILD})),
        Piece::Block("grid", json!({"view_id": GRID})),
    ])
}

async fn mock_document<'a>(server: &'a MockServer, id: &str, doc: &Doc) -> Mock<'a> {
    let state = doc.transact().encode_state_as_update_v1(&StateVector::default());
    let path = format!("/api/workspace/v1/{WS}/collab/{id}");
    server
        .mock_async(move |when, then| {
            when.method(GET).path(path);
            then.status(200)
                .json_body(ok(json!({"doc_state": state, "state_vector": []})));
        })
        .await
}

fn tree() -> Value {
    json!({"view_id": WS, "name": "Workspace", "children": [
        {"view_id": "77777777-7777-7777-7777-777777777777", "name": "General", "children": [
            {"view_id": DOC, "name": "Notes", "children": [
                {"view_id": CHILD, "name": "Meeting", "children": []},
            ]},
            {"view_id": MENTIONED, "name": "Roadmap", "children": []},
            {"view_id": GRID, "name": "Tasks", "children": []},
        ]},
    ]})
}

async fn mock_folder(server: &MockServer) -> Mock<'_> {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/folder"))
                .query_param("depth", "10");
            then.status(200).json_body(ok(tree()));
        })
        .await
}

#[tokio::test]
async fn mentions_sub_pages_and_databases_show_their_names() {
    let server = MockServer::start_async().await;
    let collab = mock_document(&server, DOC, &three_references()).await;
    let folder = mock_folder(&server).await;
    let ctx = ctx_for(&server).await;
    let out = ops::get_markdown(&ctx, DOC).await.expect("markdown");
    assert_eq!(out["markdown"], NAMED);
    assert_eq!(out["name"], Value::Null);
    collab.assert_calls_async(1).await;
    folder.assert_calls_async(1).await;
}

#[tokio::test]
async fn a_mention_alone_is_enough_to_ask_for_the_folder() {
    let server = MockServer::start_async().await;
    mock_document(&server, DOC, &document(&[Piece::Mention(MENTIONED)])).await;
    let folder = mock_folder(&server).await;
    let ctx = ctx_for(&server).await;
    let out = ops::get_markdown(&ctx, DOC).await.expect("markdown");
    assert_eq!(out["markdown"], format!("[Roadmap]({MENTIONED})\n"));
    folder.assert_calls_async(1).await;
}

#[tokio::test]
async fn a_path_shows_the_title_and_the_names() {
    let server = MockServer::start_async().await;
    mock_document(&server, DOC, &three_references()).await;
    let folder = mock_folder(&server).await;
    let ctx = ctx_for(&server).await;
    let out = ops::get_markdown(&ctx, "General/Notes").await.expect("markdown");
    assert_eq!(out["markdown"], format!("# Notes\n\n{NAMED}"));
    folder.assert_calls_async(1).await;
}

#[tokio::test]
async fn a_document_without_references_given_by_id_asks_for_no_folder() {
    let server = MockServer::start_async().await;
    mock_document(&server, DOC, &document(&[Piece::Text("Plain")])).await;
    let folder = mock_folder(&server).await;
    let ctx = ctx_for(&server).await;
    let out = ops::get_markdown(&ctx, DOC).await.expect("markdown");
    assert_eq!(out["markdown"], "Plain\n");
    folder.assert_calls_async(0).await;
}

#[tokio::test]
async fn a_refused_folder_request_leaves_the_generic_labels() {
    let server = MockServer::start_async().await;
    mock_document(&server, DOC, &three_references()).await;
    let folder = server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(403)
                .json_body(json!({"code": 1012, "message": "not enough permissions"}));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let out = ops::get_markdown(&ctx, DOC).await.expect("markdown");
    assert_eq!(out["markdown"], GENERIC);
    folder.assert_calls_async(1).await;
}

#[tokio::test]
async fn a_slow_folder_request_does_not_hold_up_the_document() {
    let server = MockServer::start_async().await;
    mock_document(&server, DOC, &three_references()).await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(tree())).delay(std::time::Duration::from_secs(5));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let limit = std::time::Duration::from_millis(200);
    let asked = std::time::Instant::now();
    let out = ops::get_markdown_with_limit(&ctx, DOC, limit).await.expect("markdown");
    assert_eq!(out["markdown"], GENERIC);
    assert!(asked.elapsed() < std::time::Duration::from_secs(4), "{:?}", asked.elapsed());
}

#[tokio::test]
async fn an_id_that_the_tree_does_not_list_keeps_the_generic_label() {
    let server = MockServer::start_async().await;
    let doc = document(&[Piece::Mention(UNKNOWN), Piece::Mention(MENTIONED)]);
    mock_document(&server, DOC, &doc).await;
    mock_folder(&server).await;
    let ctx = ctx_for(&server).await;
    let out = ops::get_markdown(&ctx, DOC).await.expect("markdown");
    assert_eq!(
        out["markdown"],
        format!("[Page]({UNKNOWN})\n\n[Roadmap]({MENTIONED})\n")
    );
}

#[tokio::test]
async fn a_row_body_shows_the_names() {
    let server = MockServer::start_async().await;
    let collab = mock_document(&server, ROW_DOC, &three_references()).await;
    let folder = mock_folder(&server).await;
    let ctx = ctx_for(&server).await;
    let out = ops::get_markdown(&ctx, &format!("row:{ROW}")).await.expect("markdown");
    assert_eq!(out["markdown"], NAMED);
    collab.assert_calls_async(1).await;
    folder.assert_calls_async(1).await;
}
