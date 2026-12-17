use appf_core::{AppFlowyClient, Ctx};
use appf_folder::{
    extra_with, info_lines, lock_body, page_history, page_lock, page_restore_version, page_width,
    parse_width, shown_versions, version_rows, width_of, width_text, width_value, Width,
};
use httpmock::prelude::*;
use serde_json::{json, Value};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const PAGE: &str = "a0000005-0000-4000-8000-000000000005";
const OLD: &str = "01a28486-1700-7e40-9b96-76b8d3d6847b";
const NEWER: &str = "01a28486-3dd5-7483-b8d3-c82c3dab33d9";
const GONE: &str = "01a28486-0000-7000-8000-000000000000";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "ok", "data": data})
}

fn view(server: &MockServer, view: Value) {
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/view/{PAGE}"))
            .query_param("depth", "0");
        then.status(200).json_body(ok(view));
    });
}

fn history(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/collab/{PAGE}/history"));
        then.status(200).json_body(ok(json!([
            {"version": NEWER, "parent": OLD, "name": null, "created_at": "2026-12-17T15:01:59Z",
             "editors": [], "is_deleted": false},
            {"version": GONE, "parent": null, "name": "deleted", "created_at": "2026-12-17T15:01:55Z",
             "editors": [], "is_deleted": true},
            {"version": OLD, "parent": null, "name": "Before the review",
             "created_at": "2026-12-17T15:01:49Z", "editors": [7], "is_deleted": false},
        ])));
    });
}

#[test]
fn a_width_is_default_full_or_pixels_in_the_range_of_the_web_app() {
    assert_eq!(parse_width("default"), Ok(Width::Default));
    assert_eq!(parse_width("Full"), Ok(Width::Full));
    assert_eq!(parse_width("960"), Ok(Width::Fixed(960)));
    assert_eq!(parse_width("480px"), Ok(Width::Fixed(480)));
    assert_eq!(parse_width("1920"), Ok(Width::Fixed(1920)));
    for refused in ["479", "1921", "wide", "", "-600", "960.5"] {
        assert!(parse_width(refused).is_err(), "{refused}");
    }
}

#[test]
fn a_width_is_stored_as_the_web_app_stores_it() {
    assert_eq!(width_value(Width::Default), None);
    assert_eq!(width_value(Width::Full), Some(json!({"mode": "full"})));
    assert_eq!(
        width_value(Width::Fixed(700)),
        Some(json!({"mode": "fixed", "max_width": 700}))
    );
}

#[test]
fn a_stored_width_is_read_as_the_web_app_reads_it() {
    let read = |extra: Value| width_text(width_of(&extra));
    assert_eq!(read(json!({})), "default");
    assert_eq!(read(Value::Null), "default");
    assert_eq!(read(json!({"document_width": {"mode": "full"}})), "full");
    assert_eq!(
        read(json!({"document_width": {"mode": "fixed", "max_width": 700}})),
        "700 px"
    );
    assert_eq!(
        read(json!(
            "{\"document_width\":{\"mode\":\"fixed\",\"max_width\":1200}}"
        )),
        "1200 px"
    );
    assert_eq!(
        read(json!({"document_width": {"mode": "fixed", "max_width": 5000}})),
        "default"
    );
    assert_eq!(read(json!({"document_width": {"mode": "odd"}})), "default");
}

#[test]
fn a_new_width_keeps_the_other_settings_of_the_page() {
    let extra = json!({"cover": {"type": "color", "value": "x"}, "is_pinned": true});
    assert_eq!(
        extra_with(&extra, "document_width", width_value(Width::Full)),
        json!({"cover": {"type": "color", "value": "x"}, "is_pinned": true,
               "document_width": {"mode": "full"}})
    );
    let wide = json!({"cover": 1, "document_width": {"mode": "full"}});
    assert_eq!(
        extra_with(&wide, "document_width", None),
        json!({"cover": 1})
    );
}

#[test]
fn a_lock_sends_the_name_and_the_icon_back_so_the_server_keeps_them() {
    let icon = json!({"ty": 0, "value": "🚀"});
    assert_eq!(
        lock_body(&json!({"name": "Notes", "icon": icon}), true),
        json!({"name": "Notes", "icon": icon, "is_locked": true})
    );
    assert_eq!(
        lock_body(&json!({"name": "Notes", "icon": null}), false),
        json!({"name": "Notes", "is_locked": false})
    );
    assert_eq!(
        lock_body(
            &json!({"name": "Notes", "icon": {"ty": 0, "value": ""}}),
            true
        ),
        json!({"name": "Notes", "is_locked": true})
    );
}

#[test]
fn page_info_shows_the_width_of_a_document_only() {
    let page = json!({"name": "N", "layout": 0, "extra": {"document_width": {"mode": "full"}}});
    assert!(info_lines(&page).contains(&"width:       full".to_string()));
    let grid = json!({"name": "G", "layout": 1});
    assert!(!info_lines(&grid)
        .iter()
        .any(|line| line.starts_with("width:")));
}

#[test]
fn the_history_hides_deleted_versions_as_the_web_app_does() {
    let all = json!([
        {"version": "a", "is_deleted": false},
        {"version": "b", "is_deleted": true},
        {"version": "c", "deleted_at": "2026-12-17T15:01:49Z"},
        {"version": "d", "deleted_at": null},
    ]);
    let ids: Vec<Value> = shown_versions(&all)
        .iter()
        .map(|version| version["version"].clone())
        .collect();
    assert_eq!(ids, vec![json!("a"), json!("d")]);
    assert_eq!(
        version_rows(&shown_versions(&json!([
            {"version": "a", "created_at": "2026-12-17T15:01:49Z", "name": null},
        ]))),
        vec![vec![
            "a".to_string(),
            "2026-12-17T15:01:49Z".into(),
            "-".into()
        ]]
    );
}

#[tokio::test]
async fn lock_patches_the_page_with_its_name_and_icon() {
    let server = MockServer::start_async().await;
    let icon = json!({"ty": 0, "value": "🚀"});
    view(
        &server,
        json!({"view_id": PAGE, "name": "Notes", "layout": 0, "icon": icon}),
    );
    let patch = server.mock(|when, then| {
        when.method(PATCH)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}"))
            .json_body(json!({"name": "Notes", "icon": icon, "is_locked": true}));
        then.status(200).json_body(ok(Value::Null));
    });
    page_lock(&ctx(&server).await, PAGE, true).await.unwrap();
    patch.assert();
}

#[tokio::test]
async fn lock_and_width_refuse_a_database_and_a_space() {
    let server = MockServer::start_async().await;
    view(
        &server,
        json!({"view_id": PAGE, "name": "Bugs", "layout": 1}),
    );
    let c = ctx(&server).await;
    let refused = page_lock(&c, PAGE, true).await.unwrap_err().to_string();
    assert!(refused.contains("is a grid"), "{refused}");
    assert!(refused.contains("only for document pages"), "{refused}");
    let refused = page_width(&c, PAGE, Width::Full)
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("is a grid"), "{refused}");
}

#[tokio::test]
async fn width_keeps_the_cover_and_sends_the_web_app_form() {
    let server = MockServer::start_async().await;
    view(
        &server,
        json!({"view_id": PAGE, "name": "Notes", "layout": 0,
               "extra": "{\"cover\":{\"type\":\"color\",\"value\":\"c\",\"offset\":0}}"}),
    );
    let update = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}/update-extra"))
            .is_true(|req| {
                let body: Value = serde_json::from_slice(req.body().as_ref()).unwrap();
                let extra: Value = serde_json::from_str(body["extra"].as_str().unwrap()).unwrap();
                extra
                    == json!({"cover": {"type": "color", "value": "c", "offset": 0},
                              "document_width": {"mode": "fixed", "max_width": 1200}})
            });
        then.status(200).json_body(ok(Value::Null));
    });
    page_width(&ctx(&server).await, PAGE, Width::Fixed(1200))
        .await
        .unwrap();
    update.assert();
}

#[tokio::test]
async fn width_refuses_a_locked_page() {
    let server = MockServer::start_async().await;
    view(
        &server,
        json!({"view_id": PAGE, "name": "Notes", "layout": 0, "is_locked": true}),
    );
    let refused = page_width(&ctx(&server).await, PAGE, Width::Full)
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("is locked"), "{refused}");
    assert!(refused.contains("appf page unlock"), "{refused}");
}

#[tokio::test]
async fn restore_sends_the_version_the_history_lists() {
    let server = MockServer::start_async().await;
    view(
        &server,
        json!({"view_id": PAGE, "name": "Notes", "layout": 0}),
    );
    history(&server);
    let revert = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/collab/{PAGE}/revert"))
            .json_body(json!({"version": OLD, "collab_type": 0}));
        then.status(200)
            .json_body(ok(json!({"collab_version": OLD})));
    });
    page_restore_version(&ctx(&server).await, PAGE, OLD)
        .await
        .unwrap();
    revert.assert();
}

#[tokio::test]
async fn restore_refuses_a_version_the_history_does_not_list() {
    let server = MockServer::start_async().await;
    view(
        &server,
        json!({"view_id": PAGE, "name": "Notes", "layout": 0}),
    );
    history(&server);
    let revert = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/collab/{PAGE}/revert"));
        then.status(200).json_body(ok(Value::Null));
    });
    let c = ctx(&server).await;
    for (version, because) in [
        (GONE, "has no version"),
        ("01a28486-9999-7000-8000-000000000000", "has no version"),
        ("v1", "is not a version id"),
    ] {
        let refused = page_restore_version(&c, PAGE, version)
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains(because), "{refused}");
    }
    revert.assert_calls(0);
}

#[tokio::test]
async fn history_show_reads_the_saved_state_of_that_version() {
    let server = MockServer::start_async().await;
    view(
        &server,
        json!({"view_id": PAGE, "name": "Notes", "layout": 0}),
    );
    history(&server);
    let shown = server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/collab/{PAGE}/history/{OLD}"))
            .query_param("collab_type", "0");
        then.status(200)
            .header("content-type", "application/octet-stream")
            .body(saved_document("Before the review"));
    });
    page_history(&ctx(&server).await, PAGE, Some(OLD))
        .await
        .unwrap();
    shown.assert();
}

fn saved_document(text: &str) -> Vec<u8> {
    use yrs::types::text::TextPrelim;
    use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};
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
    for (id, ty, parent, kids, ext) in [
        ("page", "page", "", "page", None),
        ("p1", "paragraph", "page", "k1", Some("t1")),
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
                ("external_id", ext.map_or(In::Any(Any::Null), In::from)),
                (
                    "external_type",
                    ext.map_or(In::Any(Any::Null), |_| In::from("text")),
                ),
            ]),
        );
    }
    texts.insert(&mut txn, "t1", TextPrelim::new(text));
    children.insert(&mut txn, "page", ArrayPrelim::from(vec![In::from("p1")]));
    children.insert(&mut txn, "k1", ArrayPrelim::from(Vec::<In>::new()));
    drop(txn);
    let state = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    state
}
