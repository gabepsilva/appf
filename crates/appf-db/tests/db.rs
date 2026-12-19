mod printed;

use std::sync::{Arc, Mutex};

use appf_core::collab::{decode_document, Document};
use appf_core::{AppFlowyClient, Ctx};
use appf_db::{cell_value, display_cell, normalize_fields, parse_cell_arg, run, Cmd};
use clap::Parser;
use httpmock::prelude::*;
use httpmock::HttpMockRequest;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::updates::decoder::Decode;
use yrs::{ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact, Update};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const DB: &str = "a0000002-0000-4000-8000-000000000002";
const VIEW: &str = "a0000003-0000-4000-8000-000000000003";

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

async fn exec(ctx: &Ctx, line: &str) -> appf_core::Result<()> {
    let mut args = vec!["appf"];
    args.extend(line.split_whitespace());
    let args: Vec<String> = args.iter().map(|a| a.replace('_', " ")).collect();
    let cli = Cli::try_parse_from(args).expect("parse");
    run(ctx, cli.cmd).await
}

fn ok(data: Value) -> Value {
    json!({"data": data, "code": 0, "message": "ok"})
}

fn fields_body() -> Value {
    ok(json!([
        {"id": "f1", "name": "Name", "field_type": "RichText", "field_type_id": 0, "type_option": {}, "is_primary": true},
        {"id": "f2", "name": "Done", "field_type": "Checkbox", "field_type_id": 5, "type_option": {}, "is_primary": false},
        {"id": "f3", "name": "Tags", "field_type": "MultiSelect", "field_type_id": 4,
         "type_option": {"content": {"options": [{"id": "o1", "name": "red"}]}}, "is_primary": false}
    ]))
}

async fn mock_db_list(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database"));
            then.status(200).json_body(ok(json!([
                {"id": DB, "views": [{"view_id": VIEW, "name": "Grid", "layout": 1}]}
            ])));
        })
        .await;
}

async fn mock_fields(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/fields"));
            then.status(200).json_body(fields_body());
        })
        .await;
}

async fn mock_database_collab(server: &MockServer) {
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    root.insert(
        &mut doc.transact_mut(),
        "database",
        MapPrelim::from([("id", DB)]),
    );
    let bytes = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DB}"));
            then.status(200)
                .json_body(ok(json!({"doc_state": bytes, "state_vector": []})));
        })
        .await;
}

async fn mock_raw_rows(server: &MockServer) {
    mock_database_collab(server).await;
    for path in [
        format!("/api/workspace/{WS}/collab_list"),
        "/api/user/profile".to_string(),
    ] {
        server
            .mock_async(move |when, then| {
                when.path(path);
                then.status(200).json_body(ok(json!({})));
            })
            .await;
    }
}

#[test]
fn cell_args_split_at_the_first_equals() {
    assert_eq!(
        parse_cell_arg("Name=a=b").unwrap(),
        ("Name".into(), "a=b".into())
    );
    assert!(parse_cell_arg("no equals").is_err());
    assert!(parse_cell_arg("=x").is_err());
}

#[test]
fn values_follow_the_field_type() {
    let fields = appf_core::collab_edit::parse_fields(&normalize_fields(&fields_body()["data"]));
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[1].field_type, 5);
    assert_eq!(cell_value(&fields[1], "true").unwrap(), json!(true));
    assert!(cell_value(&fields[1], "maybe").is_err());
    assert_eq!(
        cell_value(&fields[2], "red, blue").unwrap(),
        json!(["red", "blue"])
    );
    assert_eq!(cell_value(&fields[0], "7").unwrap(), json!("7"));
}

#[test]
fn cells_show_as_one_line() {
    assert_eq!(display_cell(&json!(["a", "b"])), "a, b");
    assert_eq!(display_cell(&json!(null)), "");
    let checklist = json!({
        "options": [{"id": "1", "name": "a", "color": "Purple"}, {"id": "2", "name": "b", "color": "Purple"}],
        "selected_option_ids": ["2"]
    });
    assert_eq!(display_cell(&checklist), "[ ] a, [x] b");
    assert_eq!(display_cell(&json!(checklist.to_string())), "[ ] a, [x] b");
    assert_eq!(
        display_cell(&json!({"options": [], "selected_option_ids": []})),
        ""
    );
    assert_eq!(display_cell(&json!("{not json}")), "{not json}");
    assert_eq!(
        display_cell(
            &json!({"start": "2026-12-24T10:00:00+00:00", "pretty_start_date": "2026-12-24", "end": null})
        ),
        "2026-12-24"
    );
    let all_day = json!({
        "start": "2026-12-24T07:00:00-05:00",
        "include_time": false,
        "pretty_start_date": "2026-12-24",
        "pretty_start_datetime": "2026-12-24 07:00:00 EST",
        "end": "2026-12-26T07:00:00-05:00",
        "pretty_end_date": "2026-12-26",
        "pretty_end_datetime": "2026-12-26 07:00:00 EST"
    });
    assert_eq!(display_cell(&all_day), "2026-12-24 -> 2026-12-26");
}

#[tokio::test]
async fn list_and_fields_read_the_database_endpoints() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_database_collab(&server).await;
    let c = ctx(&server).await;
    exec(&c, "db list").await.unwrap();
    exec(&c, &format!("db fields {VIEW}")).await.unwrap();
}

#[tokio::test]
async fn rows_whose_batch_read_the_server_asks_to_retry_later_are_read_again() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_database_collab(&server).await;
    let calls = Arc::new(Mutex::new(0usize));
    let seen = Arc::clone(&calls);
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/collab_list"));
            then.respond_with(move |_: &HttpMockRequest| {
                let mut count = seen.lock().unwrap();
                *count += 1;
                let body = if *count == 1 {
                    json!({"code": -5, "message": "full-collab request replay budget exceeded (context=batch_full_collab, object_id=r1, collab_type=DatabaseRow, reason=ScanLimited); snapshot requested, retry later"})
                } else {
                    ok(json!({}))
                };
                httpmock::HttpMockResponse::builder()
                    .status(200)
                    .header("content-type", "application/json")
                    .body(body.to_string())
                    .build()
            });
        })
        .await;
    server
        .mock_async(|when, then| {
            when.path("/api/user/profile");
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"));
            then.status(200).json_body(ok(json!([{"id": "r1"}])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200)
                .json_body(ok(json!([{"id": "r1", "cells": {"Name": "a"}}])));
        })
        .await;
    let c = ctx(&server).await;
    exec(&c, &format!("db rows {DB}")).await.unwrap();
    assert_eq!(*calls.lock().unwrap(), 2);
}

const SNAPSHOT_ASKED: &str = "full-collab request replay budget exceeded (context=batch_full_collab, object_id=made-up-row, collab_type=DatabaseRow, reason=ScanLimited); snapshot requested, retry later";

#[tokio::test]
async fn a_row_the_server_does_not_read_alone_is_read_together_with_another_row() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_raw_rows(&server).await;
    let detail = format!("/api/workspace/{WS}/database/{DB}/row/detail");
    let alone = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(detail.clone())
                .query_param("ids", ROW);
            then.status(200)
                .json_body(json!({"code": -5, "message": SNAPSHOT_ASKED}));
        })
        .await;
    let with_another = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(detail.clone())
                .query_param("ids", format!("{ROW},r2"));
            then.status(200).json_body(ok(json!([
                {"id": "r2", "cells": {"Name": "another"}},
                {"id": ROW, "cells": {"Name": "x"}}
            ])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"));
            then.status(200)
                .json_body(ok(json!([{"id": ROW}, {"id": "r2"}])));
        })
        .await;
    let c = ctx(&server).await;
    exec(&c, &format!("db row set {DB} {ROW} --cell Nope=1"))
        .await
        .expect_err("no such field, and the row was found");
    assert_eq!(alone.calls_async().await, 5);
    with_another.assert_async().await;
}

#[tokio::test]
async fn a_row_the_batch_read_is_asked_to_retry_later_is_read_from_its_own_collab() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_database_collab(&server).await;
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/collab_list"));
            then.status(200).json_body(ok(json!({
                "r1": {"Failed": {"error": SNAPSHOT_ASKED}},
                "r2": {"Failed": {"error": "Record not found"}}
            })));
        })
        .await;
    let own_collab = |id: &'static str| {
        let row = Doc::new();
        let data = row.get_or_insert_map("data");
        data.insert(&mut row.transact_mut(), "data", MapPrelim::default());
        let row_state = state_of(&row);
        server.mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{id}"))
                .query_param("collab_type", "4");
            then.status(200)
                .json_body(ok(json!({"doc_state": row_state, "state_vector": []})));
        })
    };
    let (asked_to_retry, not_found) = (own_collab("r1").await, own_collab("r2").await);
    server
        .mock_async(|when, then| {
            when.path("/api/user/profile");
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"));
            then.status(200)
                .json_body(ok(json!([{"id": "r1"}, {"id": "r2"}])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200).json_body(ok(json!([
                {"id": "r1", "cells": {"Name": "a"}}, {"id": "r2", "cells": {"Name": "b"}}
            ])));
        })
        .await;
    let c = ctx(&server).await;
    exec(&c, &format!("db rows {DB}")).await.unwrap();
    asked_to_retry.assert_async().await;
    assert_eq!(not_found.calls_async().await, 0);
}

#[tokio::test]
async fn rows_asks_for_details_of_the_limited_ids() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_raw_rows(&server).await;
    let ids = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"));
            then.status(200)
                .json_body(ok(json!([{"id": "r1"}, {"id": "r2"}, {"id": "r3"}])));
        })
        .await;
    let detail = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"))
                .query_param("ids", "r1,r2")
                .query_param("with_doc", "false");
            then.status(200).json_body(ok(json!([
                {"id": "r1", "cells": {"Name": "a"}}, {"id": "r2", "cells": {"Name": "b"}}
            ])));
        })
        .await;
    let c = ctx(&server).await;
    exec(&c, &format!("db rows {DB} --limit 2")).await.unwrap();
    ids.assert_async().await;
    detail.assert_async().await;
}

#[tokio::test]
async fn rows_updated_after_uses_the_updated_endpoint() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_raw_rows(&server).await;
    let updated = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/updated"))
                .query_param("after", "2026-12-01T00:00:00Z");
            then.status(200)
                .json_body(ok(json!([{"row_id": "r9", "updated_at": "x"}])));
        })
        .await;
    let detail = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"))
                .query_param("ids", "r9");
            then.status(200)
                .json_body(ok(json!([{"id": "r9", "cells": {}}])));
        })
        .await;
    let c = ctx(&server).await;
    exec(
        &c,
        &format!("db rows {DB} --updated-after 2026-12-01T00:00:00Z"),
    )
    .await
    .unwrap();
    updated.assert_async().await;
    detail.assert_async().await;
}

#[tokio::test]
async fn row_add_posts_cells_by_field_name() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    let post = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"))
                .json_body(json!({
                    "cells": {"Name": "x", "Done": true, "Tags": ["red"]}
                }));
            then.status(200).json_body(ok(json!(ROW)));
        })
        .await;
    let body = mock_row_body(&server, &[]).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &format!("db row add {DB} --cell Name=x --cell f2=true --cell Tags=red --doc #_hi"),
    )
    .await
    .unwrap();
    post.assert_async().await;
    assert_eq!(body.appended()[0]["type"], "heading");
}

const ROW: &str = "a0000009-0000-4000-8000-000000000009";

fn row_doc() -> String {
    uuid::Uuid::new_v5(&uuid::Uuid::parse_str(ROW).unwrap(), b"document_id").to_string()
}

fn page_of(paragraphs: &[(&str, &str)]) -> Doc {
    let empty = || MapPrelim::from_iter(Vec::<(&str, In)>::new());
    let doc = Doc::new();
    let root = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = root.insert(&mut txn, "document", empty());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty());
    let meta = document.insert(&mut txn, "meta", empty());
    let children = meta.insert(&mut txn, "children_map", empty());
    let texts = meta.insert(&mut txn, "text_map", empty());
    let block = |id: &str, ty: &str, parent: &str| {
        MapPrelim::from_iter(vec![
            ("id", In::from(id)),
            ("ty", In::from(ty)),
            ("parent", In::from(parent)),
            ("children", In::from(id)),
            ("data", In::from("{}")),
            ("external_id", In::from(id)),
            ("external_type", In::from("text")),
        ])
    };
    blocks.insert(&mut txn, "page", block("page", "page", ""));
    for (id, text) in paragraphs {
        blocks.insert(&mut txn, *id, block(id, "paragraph", "page"));
        texts.insert(&mut txn, *id, TextPrelim::new(*text));
        children.insert(&mut txn, *id, ArrayPrelim::from(Vec::<In>::new()));
    }
    let ids: Vec<In> = paragraphs.iter().map(|(id, _)| In::from(*id)).collect();
    children.insert(&mut txn, "page", ArrayPrelim::from(ids));
    drop(txn);
    doc
}

fn state_of(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

type Bodies = Arc<Mutex<Vec<Value>>>;

struct RowBody {
    page: Doc,
    appends: Bodies,
    pushes: Bodies,
}

impl RowBody {
    fn appended(&self) -> Vec<Value> {
        self.appends
            .lock()
            .unwrap()
            .iter()
            .flat_map(|body| body["blocks"].as_array().cloned().unwrap_or_default())
            .collect()
    }

    fn after_pushes(&self) -> Document {
        let after = Doc::new();
        let mut txn = after.transact_mut();
        txn.apply_update(Update::decode_v1(&state_of(&self.page)).unwrap())
            .unwrap();
        for push in self.pushes.lock().unwrap().iter() {
            let bytes: Vec<u8> = serde_json::from_value(push["doc_state"].clone()).unwrap();
            txn.apply_update(Update::decode_v1(&bytes).unwrap())
                .unwrap();
        }
        drop(txn);
        decode_document(&state_of(&after)).unwrap()
    }
}

fn keep(bodies: &Bodies) -> impl Fn(&HttpMockRequest) -> bool + Send + Sync + 'static {
    let bodies = bodies.clone();
    move |req| {
        if let Ok(body) = serde_json::from_slice::<Value>(req.body().as_ref()) {
            bodies.lock().unwrap().push(body);
        }
        true
    }
}

async fn mock_row_body(server: &MockServer, paragraphs: &[(&str, &str)]) -> RowBody {
    let page = page_of(paragraphs);
    let doc_id = row_doc();
    let page_state = state_of(&page);
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{doc_id}"))
                .query_param("collab_type", "0");
            then.status(200)
                .json_body(ok(json!({"doc_state": page_state, "state_vector": []})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/collab/{doc_id}/collab-exists"));
            then.status(200).json_body(ok(json!({"exists": true})));
        })
        .await;
    let row_state = state_of(&Doc::new());
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}"))
                .query_param("collab_type", "4");
            then.status(200)
                .json_body(ok(json!({"doc_state": row_state, "state_vector": []})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/web-update"));
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    let (appends, pushes) = (Bodies::default(), Bodies::default());
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!(
                    "/api/workspace/{WS}/page-view/{doc_id}/append-block"
                ))
                .is_true(keep(&appends));
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{doc_id}/web-update"))
                .is_true(keep(&pushes));
            then.status(200).json_body(ok(Value::Null));
        })
        .await;
    RowBody {
        page,
        appends,
        pushes,
    }
}

async fn mock_row_body_nobody_can_read(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{}", row_doc()));
            then.status(200)
                .json_body(json!({"code": 1017, "message": "the document is broken"}));
        })
        .await;
}

async fn print_a_row_with_a_body_of_two_paragraphs(json: bool, readable: bool) {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_raw_rows(&server).await;
    if readable {
        mock_row_body(&server, &[("a", "First line."), ("b", "Second line.")]).await;
    } else {
        mock_row_body_nobody_can_read(&server).await;
    }
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200).json_body(ok(json!([{
                "id": ROW, "cells": {"Name": "x"}, "has_doc": true, "doc": "First line.Second line."
            }])));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    let c = Ctx::for_test(client, json, Some(WS.into()));
    exec(&c, &format!("db row get {DB} {ROW}")).await.unwrap();
}

#[tokio::test]
async fn row_get_shows_the_body_of_a_row_block_by_block_as_doc_get_does() {
    if let Some(json) = printed::json_wanted() {
        print_a_row_with_a_body_of_two_paragraphs(json, true).await;
        return;
    }
    let name = "row_get_shows_the_body_of_a_row_block_by_block_as_doc_get_does";
    let text = printed::run_again(name, false);
    assert!(text.stderr.is_empty(), "{}", text.stderr);
    assert!(
        text.stdout
            .contains("document:\nFirst line.\n\nSecond line.\n"),
        "{}",
        text.stdout
    );
    assert_eq!(
        printed::run_again(name, true).json()["doc"],
        "First line.\n\nSecond line."
    );
}

#[tokio::test]
async fn row_get_shows_the_cells_and_the_text_the_server_sends_when_the_body_cannot_be_read() {
    if let Some(json) = printed::json_wanted() {
        print_a_row_with_a_body_of_two_paragraphs(json, false).await;
        return;
    }
    let name = "row_get_shows_the_cells_and_the_text_the_server_sends_when_the_body_cannot_be_read";
    let text = printed::run_again(name, false);
    assert!(
        text.stderr.contains("the document is broken"),
        "{}",
        text.stderr
    );
    assert!(text.stdout.contains("Name"), "{}", text.stdout);
    assert!(
        text.stdout.contains("document:\nFirst line.Second line.\n"),
        "{}",
        text.stdout
    );
    let as_json = printed::run_again(name, true).json();
    assert_eq!(as_json["doc"], "First line.Second line.");
    assert_eq!(as_json["cells"]["Name"], "x");
}

async fn mock_new_row(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"))
                .json_body(json!({"cells": {"Name": "x"}}));
            then.status(200).json_body(ok(json!(ROW)));
        })
        .await;
}

#[tokio::test]
async fn row_add_writes_the_doc_through_the_markdown_of_doc_append() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_new_row(&server).await;
    let body = mock_row_body(&server, &[]).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &format!("db row add {DB} --cell Name=x --doc Pick_an_icon_such_as_<EMOJI>_here."),
    )
    .await
    .unwrap();
    let appended = body.appended();
    assert_eq!(appended.len(), 1, "{appended:?}");
    assert_eq!(appended[0]["type"], "paragraph");
    assert_eq!(
        appended[0]["data"]["delta"],
        json!([{"insert": "Pick an icon such as <EMOJI> here."}])
    );
    assert!(appended[0].get("children").is_none(), "{appended:?}");
}

#[tokio::test]
async fn row_add_says_how_to_finish_when_the_body_cannot_be_written() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_new_row(&server).await;
    server
        .mock_async(|when, then| {
            when.method(GET).path_includes("collab-exists");
            then.status(403)
                .json_body(json!({"code": 1012, "message": "not allowed"}));
        })
        .await;
    let c = ctx(&server).await;
    let err = exec(&c, &format!("db row add {DB} --cell Name=x --doc text"))
        .await
        .expect_err("the body is not written")
        .to_string();
    assert!(err.contains(&format!("Row {ROW} was created")), "{err}");
    assert!(err.contains("Do not run `appf db row add` again"), "{err}");
    assert!(
        err.contains(&format!("appf doc append row:{ROW} --file")),
        "{err}"
    );
}

async fn exec_with_doc_file(ctx: &Ctx, line: &str, markdown: &str) -> appf_core::Result<()> {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), markdown).unwrap();
    let mut args: Vec<String> = std::iter::once("appf")
        .chain(line.split_whitespace())
        .map(str::to_string)
        .collect();
    args.push("--doc-file".into());
    args.push(file.path().display().to_string());
    let cli = Cli::try_parse_from(args).expect("parse");
    run(ctx, cli.cmd).await
}

const ADA: &str = "a000000a-0000-4000-8000-00000000000a";

async fn mock_people(server: &MockServer) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/mentionable-person"));
            then.status(200).json_body(ok(json!({"persons": [
                {"person_id": ADA, "name": "Ada", "email": "ada@example.com"}
            ]})));
        })
        .await;
}

#[tokio::test]
async fn row_add_with_a_body_written_in_part_does_not_say_to_append_the_body_again() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_new_row(&server).await;
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!(
                    "/api/workspace/{WS}/page-view/{}/append-block",
                    row_doc()
                ))
                .body_includes("Second");
            then.status(500)
                .json_body(json!({"code": 1, "message": "broken"}));
        })
        .await;
    let body = mock_row_body(&server, &[]).await;
    let c = ctx(&server).await;
    let err = exec_with_doc_file(
        &c,
        &format!("db row add {DB} --cell Name=x"),
        "First\n\nSecond\n",
    )
    .await
    .expect_err("the second block is refused")
    .to_string();
    assert_eq!(body.appended().len(), 1);
    assert!(err.contains(&format!("Row {ROW} was created")), "{err}");
    assert!(err.contains("written only in part"), "{err}");
    assert!(err.contains("append only the rest"), "{err}");
    assert!(!err.contains("appf doc append row:"), "{err}");
}

#[tokio::test]
async fn row_add_whose_body_is_written_but_not_marked_does_not_say_to_append_it() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_new_row(&server).await;
    server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/v1/{WS}/collab/{ROW}/web-update"));
            then.status(500)
                .json_body(json!({"code": 1, "message": "broken"}));
        })
        .await;
    let body = mock_row_body(&server, &[]).await;
    let c = ctx(&server).await;
    let err = exec(&c, &format!("db row add {DB} --cell Name=x --doc text"))
        .await
        .expect_err("the row is not marked")
        .to_string();
    assert_eq!(body.appended().len(), 1);
    assert!(err.contains("its body was written"), "{err}");
    assert!(err.contains("Do not run the command again"), "{err}");
    assert!(!err.contains("appf doc append row:"), "{err}");
}

#[tokio::test]
async fn row_add_with_a_mention_of_no_member_in_the_doc_creates_no_row() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_people(&server).await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"));
            then.status(200).json_body(ok(json!(ROW)));
        })
        .await;
    let c = ctx(&server).await;
    let err = exec(
        &c,
        &format!("db row add {DB} --cell Name=x --doc Ask_@[x](person:nobody@example.com)"),
    )
    .await
    .expect_err("the mention is refused")
    .to_string();
    assert!(err.contains("No member"), "{err}");
    assert!(!err.contains("--content"), "{err}");
    create.assert_calls_async(0).await;
}

#[tokio::test]
async fn row_add_puts_the_row_body_as_the_page_of_a_person_it_mentions() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_people(&server).await;
    mock_new_row(&server).await;
    let body = mock_row_body(&server, &[]).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &format!("db row add {DB} --cell Name=x --doc Ask_@[x](person:ada@example.com)"),
    )
    .await
    .unwrap();
    assert_eq!(
        body.appended()[0]["data"]["delta"][1]["attributes"]["mention"],
        json!({"type": "person", "person_id": ADA, "person_name": "Ada", "page_id": row_doc()})
    );
}

#[tokio::test]
async fn row_add_with_a_doc_file_of_only_blank_lines_writes_no_body() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_new_row(&server).await;
    let body = mock_row_body(&server, &[]).await;
    let c = ctx(&server).await;
    exec_with_doc_file(&c, &format!("db row add {DB} --cell Name=x"), " \n\t\n")
        .await
        .unwrap();
    assert!(body.appended().is_empty());
}

#[tokio::test]
async fn row_upsert_with_a_mention_of_no_member_in_the_doc_changes_no_row() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_people(&server).await;
    let put = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"));
            then.status(200).json_body(ok(json!(ROW)));
        })
        .await;
    let c = ctx(&server).await;
    let err = exec(
        &c,
        &format!(
            "db row upsert {DB} --raw-key --key k1 --cell Name=x --doc Ask_@[x](person:nobody@example.com)"
        ),
    )
    .await
    .expect_err("the mention is refused")
    .to_string();
    assert!(err.contains("No member"), "{err}");
    put.assert_calls_async(0).await;
}

#[tokio::test]
async fn row_upsert_doc_replaces_the_whole_body() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    let put = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"))
                .json_body(json!({"pre_hash": "k1", "cells": {"Name": "x"}}));
            then.status(200).json_body(ok(json!(ROW)));
        })
        .await;
    let body = mock_row_body(&server, &[("old", "Old text")]).await;
    let c = ctx(&server).await;
    exec(
        &c,
        &format!("db row upsert {DB} --raw-key --key k1 --cell Name=x --doc New_<EMOJI>_text"),
    )
    .await
    .unwrap();
    put.assert_async().await;
    assert_eq!(
        body.appended()[0]["data"]["delta"],
        json!([{"insert": "New <EMOJI> text"}])
    );
    let after = body.after_pushes();
    assert!(!after.children_map["page"].contains(&"old".to_string()));
    assert!(!after.blocks.contains_key("old"));
}

#[tokio::test]
async fn row_add_rejects_an_unknown_field_before_any_write() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    let c = ctx(&server).await;
    let err = exec(&c, &format!("db row add {DB} --cell Nope=1"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("No field"), "{err}");
}

#[tokio::test]
async fn row_upsert_puts_the_key() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    let put = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path(format!("/api/workspace/{WS}/database/{DB}/row"))
                .json_body(json!({"pre_hash": "k1\u{1f}86", "cells": {"Name": "x"}}));
            then.status(200).json_body(ok(json!("derived-id")));
        })
        .await;
    let c = ctx(&server).await;
    exec(&c, &format!("db row upsert {DB} --key k1 --cell Name=x"))
        .await
        .unwrap();
    put.assert_async().await;
}

#[tokio::test]
async fn field_add_posts_name_and_type() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    let post = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/database/{DB}/fields"))
                .json_body(json!({"name": "Count", "field_type": 1}));
            then.status(200).json_body(ok(json!("fid")));
        })
        .await;
    let c = ctx(&server).await;
    exec(&c, &format!("db field add {DB} Count --type number"))
        .await
        .unwrap();
    post.assert_async().await;
}

#[tokio::test]
async fn row_set_stops_when_the_row_is_missing() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/row/detail"));
            then.status(200).json_body(ok(json!([])));
        })
        .await;
    let c = ctx(&server).await;
    let err = exec(&c, &format!("db row set {DB} {ROW} --cell Name=x"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("was not found"), "{err}");
}

async fn mock_refusal(server: &MockServer, path: String, message: &str) {
    server
        .mock_async(|when, then| {
            when.method(GET).path(path);
            then.status(400)
                .json_body(json!({"code": 1000, "message": message}));
        })
        .await;
}

#[tokio::test]
async fn a_database_given_by_its_path_is_found_with_one_folder_read_and_one_list_read() {
    let server = MockServer::start_async().await;
    let folder = server
        .mock_async(|when, then| {
            when.method(GET).path(format!("/api/workspace/{WS}/folder"));
            then.status(200).json_body(ok(json!({
                "view_id": WS, "name": "Workspace", "layout": 0,
                "children": [{"view_id": VIEW, "name": "Tasks", "layout": 1, "children": []}]
            })));
        })
        .await;
    let list = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database"));
            then.status(200)
                .json_body(ok(json!([{"id": DB, "views": [{"view_id": VIEW}]}])));
        })
        .await;
    let fields = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/database/{DB}/fields"));
            then.status(200).json_body(fields_body());
        })
        .await;
    mock_database_collab(&server).await;
    let c = ctx(&server).await;
    exec(&c, "db fields tasks").await.unwrap();
    assert_eq!((folder.calls(), list.calls(), fields.calls()), (1, 1, 1));
    let err = exec(&c, "db fields Nope").await.unwrap_err();
    assert!(
        err.to_string().starts_with("No 'Nope' under Workspace."),
        "{err}"
    );
    assert_eq!(fields.calls(), 1);
}

#[tokio::test]
async fn a_database_list_that_cannot_be_read_is_reported_before_a_wrong_path() {
    let server = MockServer::start_async().await;
    mock_refusal(
        &server,
        format!("/api/workspace/{WS}/database"),
        "the list is closed",
    )
    .await;
    mock_refusal(
        &server,
        format!("/api/workspace/{WS}/folder"),
        "the folder is closed",
    )
    .await;
    let c = ctx(&server).await;
    let err = exec(&c, "db fields Tasks").await.unwrap_err();
    assert!(err.to_string().contains("the list is closed"), "{err}");
}

#[tokio::test]
async fn rows_reports_unreadable_fields_before_unreadable_row_ids() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_refusal(
        &server,
        format!("/api/workspace/{WS}/database/{DB}/fields"),
        "no fields today",
    )
    .await;
    mock_refusal(
        &server,
        format!("/api/workspace/{WS}/database/{DB}/row"),
        "no rows today",
    )
    .await;
    let c = ctx(&server).await;
    let err = exec(&c, &format!("db rows {DB}")).await.unwrap_err();
    assert!(err.to_string().contains("no fields today"), "{err}");
}

#[tokio::test]
async fn row_set_reports_an_unreadable_row_before_unreadable_fields() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_refusal(
        &server,
        format!("/api/workspace/{WS}/database/{DB}/row/detail"),
        "no row today",
    )
    .await;
    mock_refusal(
        &server,
        format!("/api/workspace/{WS}/database/{DB}/fields"),
        "no fields today",
    )
    .await;
    let c = ctx(&server).await;
    let err = exec(&c, &format!("db row set {DB} {ROW} --cell Name=x"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no row today"), "{err}");
}

#[tokio::test]
async fn field_rm_and_option_add_name_an_unknown_field_before_an_unreadable_database() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    mock_fields(&server).await;
    mock_refusal(
        &server,
        format!("/api/workspace/v1/{WS}/collab/{DB}"),
        "no collab today",
    )
    .await;
    let c = ctx(&server).await;
    let err = exec(&c, &format!("db field rm {DB} Nope --yes"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("No field \"Nope\""), "{err}");
    let err = exec(&c, &format!("db field option add {DB} Nope red"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("No field \"Nope\""), "{err}");
    let err = exec(&c, &format!("db field rm {DB} Name --yes"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("is the primary field"), "{err}");
    let err = exec(&c, &format!("db field option add {DB} Tags blue"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no collab today"), "{err}");
}

#[tokio::test]
async fn row_favorite_remove_of_a_row_the_server_does_not_find_says_it_is_not_in_the_favorites() {
    let server = MockServer::start_async().await;
    mock_db_list(&server).await;
    server
        .mock_async(|when, then| {
            when.method(POST).path(format!(
                "/api/workspace/{WS}/page-view/{}/favorite",
                row_doc()
            ));
            then.status(404)
                .json_body(json!({"code": 1, "message": "not found"}));
        })
        .await;
    let c = ctx(&server).await;
    let err = exec(&c, &format!("db row favorite {DB} {ROW} --remove"))
        .await
        .expect_err("the row is not a favorite")
        .to_string();
    assert!(err.contains("is not in the favorites"), "{err}");
}
