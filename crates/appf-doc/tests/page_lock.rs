use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use appf_core::render::document_to_markdown;
use appf_core::{AppFlowyClient, Ctx};
use appf_doc::actions::{self, TurnKind};
use appf_doc::comment::{self, AddCommentArgs};
use appf_doc::edit::top_level_blocks;
use appf_doc::layout::{self, Switch, TableSettings};
use appf_doc::modify;
use appf_doc::slash::{self, BlockSpec};
use clap::ValueEnum;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use yrs::updates::decoder::Decode;
use yrs::{ArrayPrelim, Doc, In, Map, MapPrelim, Transact, Update};

mod common;
use common::*;

const COMMENT: &str = "the-new-comment";
const READ_TAKES: Duration = Duration::from_millis(150);

fn apply(doc: &Doc, bytes: &[u8]) {
    let update = Update::decode_v1(bytes).expect("an update");
    doc.transact_mut().apply_update(update).expect("applies");
}

struct StoredPage {
    state: Mutex<Vec<u8>>,
    reads: AtomicUsize,
}

impl StoredPage {
    fn of(doc: &Doc) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(full_state(doc)),
            reads: AtomicUsize::new(0),
        })
    }

    async fn is_being_read(&self) {
        while self.reads.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

async fn read_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut bytes = Vec::new();
    loop {
        let mut piece = [0; 4096];
        let count = stream.read(&mut piece).await.ok()?;
        if count == 0 {
            return None;
        }
        bytes.extend_from_slice(&piece[..count]);
        let Some(end) = bytes.windows(4).position(|four| four == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .map_or(0, |length| length.trim().parse().expect("a length"));
        if bytes.len() >= end + 4 + length {
            let first = head.lines().next()?.to_string();
            return Some((first, bytes.split_off(end + 4)));
        }
    }
}

async fn serve(mut stream: TcpStream, page: Arc<StoredPage>) {
    while let Some((request, body)) = read_request(&mut stream).await {
        let data = if request.contains("/inline-comment") {
            json!({"comment_id": COMMENT})
        } else if request.starts_with("post") {
            let body: Value = serde_json::from_slice(&body).expect("json");
            let update: Vec<u8> = serde_json::from_value(body["doc_state"].clone()).expect("bytes");
            let mut stored = page.state.lock().unwrap();
            let doc = Doc::new();
            apply(&doc, &stored);
            apply(&doc, &update);
            *stored = full_state(&doc);
            Value::Null
        } else if request.contains("/collab/") {
            let state = page.state.lock().unwrap().clone();
            page.reads.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(READ_TAKES).await;
            json!({"doc_state": state, "state_vector": []})
        } else {
            json!({"is_locked": false, "layout": 0})
        };
        let answer = ok(data).to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{answer}",
            answer.len()
        );
        if stream.write_all(response.as_bytes()).await.is_err() {
            return;
        }
    }
}

async fn client_of_a_server_that_keeps_writes(address: &str) -> Ctx {
    let client = AppFlowyClient::new(None, None, address.to_string());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

async fn server_that_keeps_writes(page: Arc<StoredPage>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, Arc::clone(&page)));
        }
    });
    address
}

fn page_with(block: &BlockSpec) -> (Doc, String) {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    {
        let mut txn = doc.transact_mut();
        let document = root.insert(&mut txn, "document", empty_map());
        document.insert(&mut txn, "page_id", "page");
        let blocks = document.insert(&mut txn, "blocks", empty_map());
        let meta = document.insert(&mut txn, "meta", empty_map());
        let children = meta.insert(&mut txn, "children_map", empty_map());
        meta.insert(&mut txn, "text_map", empty_map());
        blocks.insert(
            &mut txn,
            "page",
            MapPrelim::from_iter([
                ("id", In::from("page")),
                ("ty", In::from("page")),
                ("children", In::from("page")),
                ("data", In::from("{}")),
            ]),
        );
        children.insert(&mut txn, "page", ArrayPrelim::from(Vec::<In>::new()));
    }
    slash::insert_tree(&doc, block, None).expect("inserted");
    let id = top_level_blocks(&decoded(&doc))[0].id.clone();
    (doc, id)
}

#[tokio::test]
async fn settings_of_one_table_changed_at_the_same_time_are_all_kept() {
    let spec = slash::table_from_markdown("| a | b |\n|---|---|\n| 1 | 2 |").expect("a table");
    let (doc, table) = page_with(&spec);
    let page = StoredPage::of(&doc);
    let address = server_that_keeps_writes(Arc::clone(&page)).await;
    let (first, second, third) = (
        client_of_a_server_that_keeps_writes(&address).await,
        client_of_a_server_that_keeps_writes(&address).await,
        client_of_a_server_that_keeps_writes(&address).await,
    );
    let settings =
        |header: Option<&str>, colour: Option<&str>, width: Option<&str>| TableSettings {
            header_row: header.map(|one| Switch::from_str(one, false).expect("a switch")),
            header_column: None,
            row_colours: colour
                .map(|one| one.parse().expect("a colour"))
                .into_iter()
                .collect(),
            column_colours: Vec::new(),
            column_widths: width
                .map(|one| one.parse().expect("a width"))
                .into_iter()
                .collect(),
        };
    let (header, colour, width) = (
        settings(Some("on"), None, None),
        settings(None, Some("1=lemon"), None),
        settings(None, None, Some("0=200")),
    );

    let (one, two, three) = tokio::join!(
        layout::table(&first, DOC, &table, &header),
        layout::table(&second, DOC, &table, &colour),
        layout::table(&third, DOC, &table, &width),
    );
    for done in [one, two, three] {
        done.expect("stored");
    }

    let stored = Doc::new();
    apply(&stored, &page.state.lock().unwrap());
    let data = &decoded(&stored).blocks[&table].data;
    assert_eq!(data["enable_header_row"], true, "{data:?}");
    assert!(data["row_colors"]["1"].is_string(), "{data:?}");
    assert!(data["column_widths"]["0"].is_number(), "{data:?}");
}

#[tokio::test]
async fn new_text_is_kept_when_the_block_becomes_another_kind_at_the_same_time() {
    let specs = slash::markdown_specs("- old text\n    - under it").expect("a list");
    let (doc, item) = page_with(&specs[0]);
    let page = StoredPage::of(&doc);
    let address = server_that_keeps_writes(Arc::clone(&page)).await;
    let (first, second) = (
        client_of_a_server_that_keeps_writes(&address).await,
        client_of_a_server_that_keeps_writes(&address).await,
    );

    let (text, turned) = tokio::join!(
        modify::set_text(&first, DOC, &item, Some("new text"), None, false),
        async {
            page.is_being_read().await;
            actions::turn(&second, DOC, &item, TurnKind::Heading1).await
        },
    );
    text.expect("stored");
    turned.expect("stored");

    let stored = Doc::new();
    apply(&stored, &page.state.lock().unwrap());
    let markdown = document_to_markdown(&decoded(&stored), None);
    assert!(markdown.contains("# new text"), "{markdown}");
    assert!(!markdown.contains("old text"), "{markdown}");
}

#[tokio::test]
async fn a_new_comment_is_kept_when_the_block_becomes_another_kind_at_the_same_time() {
    let specs = slash::markdown_specs("- some text\n    - under it").expect("a list");
    let (doc, item) = page_with(&specs[0]);
    let page = StoredPage::of(&doc);
    let address = server_that_keeps_writes(Arc::clone(&page)).await;
    let (first, second) = (
        client_of_a_server_that_keeps_writes(&address).await,
        client_of_a_server_that_keeps_writes(&address).await,
    );
    let new_comment = AddCommentArgs {
        path: DOC.into(),
        block_id: item.clone(),
        content: "Why?".into(),
        on: None,
        nth: 1,
    };

    let (commented, turned) = tokio::join!(comment::add(&first, &new_comment), async {
        page.is_being_read().await;
        actions::turn(&second, DOC, &item, TurnKind::Heading1).await
    });
    commented.expect("stored");
    turned.expect("stored");

    let stored = Doc::new();
    apply(&stored, &page.state.lock().unwrap());
    let document = decoded(&stored);
    let texts = format!("{:?}", document.text_map);
    assert!(document_to_markdown(&document, None).contains("# some text"));
    assert!(texts.contains(COMMENT), "{texts}");
}
