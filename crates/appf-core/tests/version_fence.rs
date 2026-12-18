use std::sync::{Arc, Mutex};

use appf_core::collab_edit::{fetch_collab_doc, push_web_update, COLLAB_TYPE_DATABASE_ROW};
use appf_core::AppFlowyClient;
use httpmock::prelude::*;
use httpmock::HttpMockResponse;
use serde_json::{json, Value};
use yrs::updates::decoder::Decode;
use yrs::{Doc, Map, ReadTxn, StateVector, Transact, Update};

const WS: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const ROW: &str = "11111111-2222-4333-8444-555555555555";
const FENCE: &str =
    "Failed to publish web collab update: document version fence changed before append";

fn answer(body: Value) -> HttpMockResponse {
    HttpMockResponse::builder()
        .status(200)
        .header("content-type", "application/json")
        .body(body.to_string())
        .build()
}

fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

fn set(doc: &Doc, key: &str, value: &str) {
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    data.insert(&mut txn, key, value);
}

fn value(doc: &Doc, key: &str) -> Option<String> {
    let data = doc.get_or_insert_map("data");
    let txn = doc.transact();
    data.get(&txn, key).map(|out| out.to_string(&txn))
}

struct FakeCollab {
    server: MockServer,
    other_writer: Doc,
    state: Arc<Mutex<Vec<u8>>>,
    posts: Arc<Mutex<Vec<Value>>>,
    gets: Arc<Mutex<usize>>,
}

async fn fake_collab(refusals: usize, versions: &'static [&'static str]) -> FakeCollab {
    let server = MockServer::start_async().await;
    let other_writer = Doc::with_client_id(1);
    set(&other_writer, "title", "old");
    let shared = Arc::new(Mutex::new(full_state(&other_writer)));
    let gets = Arc::new(Mutex::new(0usize));
    let posts: Arc<Mutex<Vec<Value>>> = Arc::default();

    let state = Arc::clone(&shared);
    let counted = Arc::clone(&gets);
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}"));
            then.respond_with(move |_| {
                let mut count = counted.lock().unwrap();
                let version = versions[(*count).min(versions.len() - 1)];
                *count += 1;
                answer(json!({"code": 0, "message": "", "data": {
                    "doc_state": *state.lock().unwrap(), "collab_version": version,
                }}))
            });
        })
        .await;
    let seen = Arc::clone(&posts);
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/web-update"));
            then.respond_with(move |request| {
                let body: Value = serde_json::from_slice(request.body_ref()).unwrap();
                let mut seen = seen.lock().unwrap();
                seen.push(body);
                if seen.len() <= refusals {
                    answer(json!({"code": -5, "message": FENCE}))
                } else {
                    answer(json!({"code": 0, "message": ""}))
                }
            });
        })
        .await;
    FakeCollab {
        server,
        other_writer,
        state: shared,
        posts,
        gets,
    }
}

impl FakeCollab {
    fn other_writer_sets(&self, key: &str, text: &str) {
        set(&self.other_writer, key, text);
        *self.state.lock().unwrap() = full_state(&self.other_writer);
    }

    fn posted_updates(&self) -> Vec<Vec<u8>> {
        self.posts
            .lock()
            .unwrap()
            .iter()
            .map(|body| {
                body["doc_state"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|byte| u8::try_from(byte.as_u64().unwrap()).unwrap())
                    .collect()
            })
            .collect()
    }
}

async fn appf_sets_mine(fake: &FakeCollab, client: &AppFlowyClient) -> appf_core::Result<usize> {
    let doc = fetch_collab_doc(client, WS, ROW, COLLAB_TYPE_DATABASE_ROW)
        .await
        .unwrap();
    let since = doc.transact().state_vector();
    set(&doc, "mine", "appf");
    fake.other_writer_sets("theirs", "other");
    push_web_update(client, WS, ROW, COLLAB_TYPE_DATABASE_ROW, &doc, &since).await
}

#[tokio::test]
async fn a_write_refused_by_the_version_fence_is_read_again_and_sent_once_more_without_losing_the_other_change(
) {
    let fake = fake_collab(1, &["v1"]).await;
    let client = AppFlowyClient::new(None, None, fake.server.base_url());
    appf_sets_mine(&fake, &client).await.unwrap();

    assert_eq!(*fake.gets.lock().unwrap(), 2);
    let updates = fake.posted_updates();
    assert_eq!(updates.len(), 2);
    for body in fake.posts.lock().unwrap().iter() {
        assert_eq!(body["version"], "v1");
    }
    let server_doc = Doc::new();
    {
        let mut txn = server_doc.transact_mut();
        txn.apply_update(Update::decode_v1(&full_state(&fake.other_writer)).unwrap())
            .unwrap();
        txn.apply_update(Update::decode_v1(&updates[1]).unwrap())
            .unwrap();
    }
    assert_eq!(value(&server_doc, "mine").as_deref(), Some("appf"));
    assert_eq!(value(&server_doc, "theirs").as_deref(), Some("other"));
    assert_eq!(value(&server_doc, "title").as_deref(), Some("old"));
    let resent = Update::decode_v1(&updates[1]).unwrap();
    let state_after_retry = {
        let txn = fake.other_writer.transact();
        txn.state_vector()
    };
    assert!(
        resent
            .state_vector()
            .iter()
            .all(|(client, _)| state_after_retry.get(client) == 0),
        "the update sent again holds only appf's own change"
    );
}

#[tokio::test]
async fn a_write_whose_page_got_another_version_meanwhile_is_not_sent_again() {
    let fake = fake_collab(1, &["v1", "v2"]).await;
    let client = AppFlowyClient::new(None, None, fake.server.base_url());
    let error = appf_sets_mine(&fake, &client)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("Someone else changed"), "{error}");
    assert!(error.contains("run the command again"), "{error}");
    assert_eq!(fake.posted_updates().len(), 1);
}

#[tokio::test]
async fn a_write_the_version_fence_keeps_refusing_fails_after_four_tries_with_a_plain_message() {
    let fake = fake_collab(usize::MAX, &["v1"]).await;
    let client = AppFlowyClient::new(None, None, fake.server.base_url());
    let error = appf_sets_mine(&fake, &client)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("Someone else changed"), "{error}");
    assert!(error.contains(FENCE), "{error}");
    assert_eq!(fake.posted_updates().len(), 4);
}

#[tokio::test]
async fn a_write_the_server_takes_at_once_is_sent_once_and_not_read_again() {
    let fake = fake_collab(0, &["v1"]).await;
    let client = AppFlowyClient::new(None, None, fake.server.base_url());
    appf_sets_mine(&fake, &client).await.unwrap();
    assert_eq!(fake.posted_updates().len(), 1);
    assert_eq!(*fake.gets.lock().unwrap(), 1);
}
