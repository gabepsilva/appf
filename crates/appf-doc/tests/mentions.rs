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
