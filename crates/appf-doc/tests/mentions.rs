use appf_core::markdown::parse_content_to_blocks;
use appf_core::mention_lookup::Mentions;
use httpmock::prelude::*;
use serde_json::{json, Value};

mod common;
use common::*;

const ADA: &str = "a2222222-2222-4222-8222-222222222222";
const PLAN: &str = "a5555555-5555-4555-8555-555555555555";

#[tokio::test]
async fn appended_markdown_gets_its_people_and_page_paths_looked_up() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/mentionable-person"));
            then.status(200).json_body(ok(json!({"persons": [
                {"person_id": ADA, "name": "Ada Example", "email": "ada@example.com"}
            ]})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(json!({
                "view_id": WS, "name": "Workspace", "children": [
                    {"view_id": "a6666666-6666-4666-8666-666666666666", "name": "General", "children": [
                        {"view_id": PLAN, "name": "Plan", "children": []}
                    ]}
                ]
            })));
        })
        .await;
    let ctx = ctx_for(&server).await;
    let blocks = parse_content_to_blocks(
        "- Ask @[Ada](person:Ada Example)\n  - see @[x](General/Plan#b-1)\n",
        "markdown",
    )
    .unwrap();
    let mut blocks: Vec<Value> = blocks
        .into_iter()
        .map(|block| serde_json::to_value(block).unwrap())
        .collect();
    let mut mentions = Mentions::new(&ctx, WS, Some(DOC));
    mentions.resolve_blocks(&mut blocks).await.unwrap();
    assert_eq!(
        blocks[0]["data"]["delta"][1]["attributes"]["mention"],
        json!({"type": "person", "person_id": ADA, "person_name": "Ada Example", "page_id": DOC})
    );
    assert_eq!(
        blocks[0]["children"][0]["data"]["delta"][1]["attributes"]["mention"],
        json!({"type": "page", "page_id": PLAN, "block_id": "b-1"})
    );
    assert_eq!(mentions.mentioned.len(), 1);
}

const UNKNOWN: &str = "a7777777-7777-4777-8777-777777777777";
const DEEP: &str = "a8888888-8888-4888-8888-888888888888";

async fn mock_folder_with_plan(server: &MockServer) -> httpmock::Mock<'_> {
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(json!({
                "view_id": WS, "name": "Workspace", "children": [
                    {"view_id": PLAN, "name": "Plan", "children": []}
                ]
            })));
        })
        .await
}

async fn mock_view<'s>(
    server: &'s MockServer,
    id: &str,
    status: u16,
    body: Value,
) -> httpmock::Mock<'s> {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/view/{id}"))
                .query_param("depth", "0");
            then.status(status).json_body(body);
        })
        .await
}

fn page_mention(id: &str) -> Vec<Value> {
    vec![json!({"type": "paragraph", "data": {"delta": [
        {"insert": "x "},
        {"insert": "$", "attributes": {"mention": {"type": "page", "page_id": id}}}
    ]}})]
}

#[tokio::test]
async fn a_mention_of_an_id_the_workspace_does_not_have_is_refused_before_any_write() {
    let server = MockServer::start_async().await;
    mock_folder_with_plan(&server).await;
    mock_view(
        &server,
        UNKNOWN,
        404,
        json!({"code": -2, "message": "view not found"}),
    )
    .await;
    let ctx = ctx_for(&server).await;
    let append = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/page-view/{DOC}/append-block"));
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let refused = appf_doc::ops::append(&ctx, DOC, &format!("x @[p]({UNKNOWN})"))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains(UNKNOWN), "{refused}");
    assert!(refused.to_string().contains("no page"), "{refused}");
    append.assert_calls_async(0).await;
}

#[tokio::test]
async fn a_mention_of_an_id_the_server_answers_with_record_not_found_is_refused() {
    let server = MockServer::start_async().await;
    mock_folder_with_plan(&server).await;
    mock_view(
        &server,
        UNKNOWN,
        200,
        json!({"code": -2, "message": "record not found"}),
    )
    .await;
    let ctx = ctx_for(&server).await;
    let mut blocks = page_mention(UNKNOWN);
    let refused = Mentions::new(&ctx, WS, Some(DOC))
        .resolve_blocks(&mut blocks)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains(UNKNOWN), "{refused}");
}

#[tokio::test]
async fn a_mention_of_an_id_in_the_folder_tree_asks_nothing_more() {
    let server = MockServer::start_async().await;
    let folder = mock_folder_with_plan(&server).await;
    let view = mock_view(&server, PLAN, 200, ok(json!({"view_id": PLAN}))).await;
    let ctx = ctx_for(&server).await;
    let mut mentions = Mentions::new(&ctx, WS, Some(DOC));
    for _ in 0..2 {
        let mut blocks = page_mention(PLAN);
        mentions.resolve_blocks(&mut blocks).await.unwrap();
        assert_eq!(
            blocks[0]["data"]["delta"][1]["attributes"]["mention"]["page_id"],
            PLAN
        );
    }
    view.assert_calls_async(0).await;
    folder.assert_calls_async(1).await;
}

#[tokio::test]
async fn a_mention_of_an_id_deeper_than_the_tree_is_checked_with_the_server() {
    let server = MockServer::start_async().await;
    mock_folder_with_plan(&server).await;
    let view = mock_view(&server, DEEP, 200, ok(json!({"view_id": DEEP}))).await;
    let ctx = ctx_for(&server).await;
    let mut mentions = Mentions::new(&ctx, WS, Some(DOC));
    for _ in 0..2 {
        let mut blocks = page_mention(DEEP);
        mentions.resolve_blocks(&mut blocks).await.unwrap();
        assert_eq!(
            blocks[0]["data"]["delta"][1]["attributes"]["mention"]["page_id"],
            DEEP
        );
    }
    view.assert_calls_async(1).await;
}

#[tokio::test]
async fn a_sub_page_mention_by_path_gets_the_id_of_the_page() {
    let server = MockServer::start_async().await;
    mock_folder_with_plan(&server).await;
    let ctx = ctx_for(&server).await;
    let mention = json!({"type": "childPage", "page_id": "Plan"});
    let mut blocks = vec![json!({"type": "paragraph", "data": {"delta": [
        {"insert": "@", "attributes": {"mention": mention}}
    ]}})];
    Mentions::new(&ctx, WS, Some(DOC))
        .resolve_blocks(&mut blocks)
        .await
        .unwrap();
    assert_eq!(
        blocks[0]["data"]["delta"][0]["attributes"]["mention"],
        json!({"type": "childPage", "page_id": PLAN})
    );
}
