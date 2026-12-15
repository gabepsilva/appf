use std::sync::{Arc, Mutex};

use appf_core::collab::Document;
use appf_core::Ctx;
use appf_doc::slash::{self, AddArgs, Kind};
use httpmock::prelude::*;
use httpmock::HttpMockResponse;
use serde_json::{json, Value};
use yrs::types::text::TextPrelim;
use yrs::types::ToJson;
use yrs::{ArrayPrelim, Doc, In, Map, Transact};

mod common;
use common::*;

const CONTAINER: &str = "33333333-3333-3333-3333-333333333333";
const PRIMARY: &str = "44444444-4444-4444-4444-444444444444";
const DATABASE: &str = "55555555-5555-5555-5555-555555555555";
const DASHBOARD: &str = "66666666-6666-6666-6666-666666666666";
const NO_RESTORE: &str = "00000000-0000-0000-0000-000000000000";
const RETRY_LATER: i64 = -5;

type Bodies = Arc<Mutex<Vec<Value>>>;

fn page_with_one_line() -> Doc {
    let doc = Doc::new();
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = data.insert(&mut txn, "document", empty_map());
    document.insert(&mut txn, "page_id", "page");
    let blocks = document.insert(&mut txn, "blocks", empty_map());
    let meta = document.insert(&mut txn, "meta", empty_map());
    let children = meta.insert(&mut txn, "children_map", empty_map());
    let texts = meta.insert(&mut txn, "text_map", empty_map());
    for (id, ty, parent) in [("page", "page", ""), ("line", "paragraph", "page")] {
        let block = blocks.insert(&mut txn, id, empty_map());
        for (key, value) in [
            ("id", id),
            ("ty", ty),
            ("parent", parent),
            ("children", id),
            ("data", "{}"),
            ("external_id", id),
            ("external_type", "text"),
        ] {
            block.insert(&mut txn, key, value);
        }
    }
    texts.insert(&mut txn, "line", TextPrelim::new("First"));
    children.insert(&mut txn, "page", ArrayPrelim::from(vec![In::from("line")]));
    children.insert(&mut txn, "line", ArrayPrelim::from(Vec::<In>::new()));
    drop(txn);
    doc
}

fn database_with_view(view: &str) -> Doc {
    let doc = Doc::new();
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let database = data.insert(&mut txn, "database", empty_map());
    let views = database.insert(&mut txn, "views", empty_map());
    views.insert(&mut txn, view, empty_map());
    drop(txn);
    doc
}

fn answer(body: Value) -> HttpMockResponse {
    HttpMockResponse::builder()
        .status(200)
        .header("content-type", "application/json")
        .body(body.to_string())
        .build()
}

async fn mock_creation(server: &MockServer, what: &str, refusals: usize) -> Bodies {
    let bodies = Bodies::default();
    let keep = bodies.clone();
    let path = format!("/api/workspace/{WS}/v2/page-view/{what}/default");
    server
        .mock_async(move |when, then| {
            when.method(POST).path(path);
            then.respond_with(move |request| {
                let body: Value = serde_json::from_slice(request.body_ref()).expect("json");
                let mut seen = keep.lock().unwrap();
                seen.push(body.clone());
                if seen.len() <= refusals {
                    return answer(json!({"code": RETRY_LATER, "message": "retry later"}));
                }
                let (view, database) = match body.get("container_id") {
                    Some(container) => (container, &body["database"]["database_id"]),
                    None => (&body["view"]["view_id"], &body["view"]["database_id"]),
                };
                answer(ok(json!({
                    "request_id": body["request_id"], "outcome": "applied",
                    "result": {"view_id": view, "database_id": database},
                })))
            });
        })
        .await;
    bodies
}

async fn mock_json(server: &MockServer, path: &'static str, data: Value) {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api{}", path.replace("WS", WS)));
            then.status(200).json_body(ok(data));
        })
        .await;
}

async fn mock_timezone(server: &MockServer) {
    let timezone = json!({"default_timezone": "Europe/Lisbon", "timezone": null});
    mock_json(
        server,
        "/user/profile",
        json!({"metadata": {"timezone": timezone}}),
    )
    .await;
}

async fn mock_source_database(server: &MockServer) {
    let extra = json!({"database_id": DATABASE});
    let container = json!({"database_id": DATABASE, "is_database_container": true});
    let folder = json!({"view_id": WS, "name": "Workspace", "children": [
        {"view_id": CONTAINER, "name": "Tasks", "layout": 1, "extra": container, "children": [
            {"view_id": DASHBOARD, "name": "Dashboard", "layout": 11, "extra": extra, "children": []},
            {"view_id": PRIMARY, "name": "Grid", "layout": 1, "extra": extra, "children": []},
        ]},
    ]});
    mock_json(server, "/workspace/WS/folder", folder).await;
    let views = json!([
        {"view_id": DASHBOARD, "name": "Dashboard", "layout": 11},
        {"view_id": PRIMARY, "name": "Grid", "layout": 1},
    ]);
    mock_json(
        server,
        "/workspace/WS/database",
        json!([{"id": DATABASE, "views": views}]),
    )
    .await;
}

async fn mock_restore_state(server: &MockServer, restore: Value) {
    server
        .mock_async(|when, then| {
            when.method(GET).path(format!(
                "/api/workspace/{WS}/database/{DATABASE}/restore-state"
            ));
            then.status(200)
                .json_body(ok(json!({"database_restore_id": restore, "version": null})));
        })
        .await;
}

async fn mock_dashboard_view(server: &MockServer) -> Bodies {
    let bodies = Bodies::default();
    let keep = bodies.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path_matches("/page-view/[^/]+/database-view$");
            then.respond_with(move |request| {
                let mut body: Value = serde_json::from_slice(request.body_ref()).expect("json");
                body["path"] = json!(request.uri().path());
                keep.lock().unwrap().push(body);
                answer(ok(json!({"view_id": DASHBOARD})))
            });
        })
        .await;
    bodies
}

async fn mock_database_content(server: &MockServer) -> (Doc, Bodies) {
    let original = database_with_view(DASHBOARD);
    let state = full_state(&original);
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path_matches("/collab/[^/]+$")
                .query_param("collab_type", "1");
            then.status(200)
                .json_body(ok(json!({"doc_state": state, "state_vector": []})));
        })
        .await;
    let bodies = Bodies::default();
    let keep = bodies.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path_matches("/collab/[^/]+/web-update$")
                .json_body_includes(r#"{"collab_type": 1}"#);
            then.respond_with(move |request| {
                keep.lock()
                    .unwrap()
                    .push(serde_json::from_slice(request.body_ref()).expect("json"));
                answer(ok(Value::Null))
            });
        })
        .await;
    (original, bodies)
}

struct Page {
    ctx: Ctx,
    original: Doc,
    pushed: Bodies,
}

impl Page {
    async fn on(server: &MockServer) -> Page {
        let original = page_with_one_line();
        mock_collab_get(server, &original).await;
        let pushed = mock_web_update(server).await;
        let ctx = ctx_for(server).await;
        Page {
            ctx,
            original,
            pushed,
        }
    }

    async fn add(&self, args: &AddArgs) -> (Value, Document) {
        let out = slash::add(&self.ctx, args).await.expect("doc add");
        let pushed = self.pushed.lock().unwrap();
        let after = apply_pushed(&self.original, pushed.last().expect("a web-update"));
        (out, decoded(&after))
    }

    async fn refuse(&self, args: &AddArgs) -> String {
        let error = slash::add(&self.ctx, args).await.expect_err("refused");
        assert!(self.pushed.lock().unwrap().is_empty());
        error.to_string()
    }
}

fn args(kind: Kind) -> AddArgs {
    AddArgs::new(DOC, kind)
}

fn linked(kind: Kind, db: &str) -> AddArgs {
    let mut args = args(kind);
    args.db = Some(db.into());
    args
}

fn only(bodies: &Bodies) -> Value {
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    bodies[0].clone()
}

fn assert_block(out: &Value, doc: &Document, ty: &str, view: &Value, database: &Value) {
    let block = &doc.blocks[out["block_id"].as_str().expect("block_id")];
    assert_eq!(block.ty, ty);
    assert_eq!(
        block.data,
        json!({"parent_id": DOC, "view_id": view, "view_ids": [view], "database_id": database})
    );
    assert_eq!(&out["created_view_id"], view);
    assert_eq!(&out["database_id"], database);
}

fn assert_uuids(values: &[&Value]) {
    for value in values {
        let id = value.as_str().expect("an id");
        assert!(appf_core::ctx::is_uuid(id), "{id}");
    }
}

#[tokio::test]
async fn a_new_database_is_made_with_the_default_request_of_the_web_app() {
    for (kind, ty, label, layout, rows, timezone) in [
        (Kind::Chart, "chart", "Chart", 3, 3, Value::Null),
        (Kind::List, "list", "List", 4, 3, Value::Null),
        (
            Kind::GalleryDatabase,
            "gallery",
            "Gallery",
            5,
            3,
            Value::Null,
        ),
        (Kind::Feed, "feed", "Feed", 6, 3, Value::Null),
        (
            Kind::Timeline,
            "timeline",
            "Timeline",
            8,
            0,
            json!("Europe/Lisbon"),
        ),
    ] {
        let server = MockServer::start_async().await;
        mock_timezone(&server).await;
        let created = mock_creation(&server, "database", 0).await;
        let (out, doc) = Page::on(&server).await.add(&args(kind)).await;
        let sent = only(&created);
        assert_eq!(sent["schema_version"], "v1");
        assert_eq!(sent["parent_view_id"], DOC);
        assert_eq!(sent["name"], "New Database");
        assert_eq!(sent["position"], json!({"kind": "start"}));
        let database = &sent["database"];
        assert_eq!(database["layout"], layout);
        assert_eq!(database["name"], label);
        assert_eq!(database["embedded"], true);
        assert_eq!(database["timezone_id"], timezone);
        let row_ids = database["initial_row_ids"].as_array().expect("row ids");
        assert_eq!(row_ids.len(), rows, "{label}");
        assert_uuids(&[
            &sent["request_id"],
            &sent["container_id"],
            &database["database_id"],
            &database["view_id"],
        ]);
        assert_uuids(&row_ids.iter().collect::<Vec<_>>());
        assert_block(
            &out,
            &doc,
            ty,
            &database["view_id"],
            &database["database_id"],
        );
    }
}

#[tokio::test]
async fn the_name_of_a_new_database_goes_on_the_page_above_its_view() {
    let server = MockServer::start_async().await;
    let created = mock_creation(&server, "database", 0).await;
    let mut a = args(Kind::List);
    a.name = Some("Books".into());
    Page::on(&server).await.add(&a).await;
    let sent = only(&created);
    assert_eq!(sent["name"], "Books");
    assert_eq!(sent["database"]["name"], "List");
}

#[tokio::test]
async fn a_timeline_of_a_user_without_a_timezone_uses_utc() {
    let server = MockServer::start_async().await;
    mock_json(&server, "/user/profile", json!({"metadata": null})).await;
    let created = mock_creation(&server, "database", 0).await;
    Page::on(&server).await.add(&args(Kind::Timeline)).await;
    assert_eq!(only(&created)["database"]["timezone_id"], "UTC");
}

#[tokio::test]
async fn a_new_dashboard_is_a_view_next_to_the_grid_that_holds_its_data() {
    let server = MockServer::start_async().await;
    let created = mock_creation(&server, "database", 0).await;
    let views = mock_dashboard_view(&server).await;
    let (database_before, seeds) = mock_database_content(&server).await;
    let (out, doc) = Page::on(&server).await.add(&args(Kind::Dashboard)).await;
    let grid = only(&created);
    assert_eq!(grid["database"]["layout"], 0);
    assert_eq!(grid["database"]["name"], "Grid");
    let (grid_view, database) = (
        &grid["database"]["view_id"],
        &grid["database"]["database_id"],
    );
    assert_eq!(
        only(&views),
        json!({
            "path": format!("/api/workspace/{WS}/page-view/{}/database-view", grid_view.as_str().unwrap()),
            "parent_view_id": DOC, "prev_view_id": grid_view, "database_id": database,
            "layout": 11, "name": "Dashboard", "embedded": true,
        })
    );
    assert_empty_dashboard(&database_before, &only(&seeds));
    assert_block(&out, &doc, "dashboard", &json!(DASHBOARD), database);
}

fn assert_empty_dashboard(before: &Doc, pushed: &Value) {
    let mut pushed = pushed.clone();
    pushed["collab_type"] = json!(0);
    let after = apply_pushed(before, &pushed);
    let data = after.get_or_insert_map("data");
    let stored = serde_json::to_value(data.to_json(&after.transact())).expect("json");
    assert_eq!(
        stored["database"]["views"][DASHBOARD]["layout_settings"],
        json!({"9": {"rows": [], "global_filters": []}})
    );
}

#[tokio::test]
async fn a_linked_view_is_made_with_the_default_request_of_the_web_app() {
    for (kind, ty, layout, timezone) in [
        (Kind::LinkedChart, "chart", 3, Value::Null),
        (Kind::LinkedList, "list", 4, Value::Null),
        (Kind::LinkedGallery, "gallery", 5, Value::Null),
        (Kind::LinkedFeed, "feed", 6, Value::Null),
        (Kind::LinkedTimeline, "timeline", 8, json!("Europe/Lisbon")),
    ] {
        let server = MockServer::start_async().await;
        mock_timezone(&server).await;
        mock_source_database(&server).await;
        mock_restore_state(&server, Value::Null).await;
        let created = mock_creation(&server, "database-view", 0).await;
        let page = Page::on(&server).await;
        let (out, doc) = page.add(&linked(kind, "Tasks")).await;
        let sent = only(&created);
        assert_eq!(sent["schema_version"], "v1");
        assert_eq!(sent["database_restore_id"], NO_RESTORE);
        assert_eq!(sent["position"], json!({"kind": "end"}));
        let view = &sent["view"];
        assert_eq!(view["database_id"], DATABASE);
        assert_eq!(view["parent_view_id"], DOC);
        assert_eq!(view["source_view_id"], PRIMARY);
        assert_eq!(view["layout"], layout);
        assert_eq!(view["name"], "View of Tasks");
        assert_eq!(view["embedded"], true);
        assert_eq!(view["timezone_id"], timezone);
        assert_uuids(&[&sent["request_id"], &view["view_id"]]);
        assert_block(&out, &doc, ty, &view["view_id"], &json!(DATABASE));
    }
}

#[tokio::test]
async fn a_linked_view_names_the_restored_version_of_the_database() {
    let server = MockServer::start_async().await;
    mock_source_database(&server).await;
    mock_restore_state(&server, json!(CONTAINER)).await;
    let created = mock_creation(&server, "database-view", 0).await;
    let page = Page::on(&server).await;
    page.add(&linked(Kind::LinkedList, "Tasks")).await;
    assert_eq!(only(&created)["database_restore_id"], CONTAINER);
}

#[tokio::test]
async fn a_linked_view_never_copies_the_settings_of_a_dashboard() {
    for db in ["Tasks", "Tasks/Grid", DATABASE, DASHBOARD] {
        let server = MockServer::start_async().await;
        mock_source_database(&server).await;
        mock_restore_state(&server, Value::Null).await;
        let created = mock_creation(&server, "database-view", 0).await;
        let page = Page::on(&server).await;
        page.add(&linked(Kind::LinkedFeed, db)).await;
        assert_eq!(only(&created)["view"]["source_view_id"], PRIMARY, "{db}");
    }
}

#[tokio::test]
async fn a_linked_view_is_named_after_the_page_of_its_database_however_it_is_given() {
    for db in ["Tasks", "Tasks/Grid", CONTAINER, PRIMARY, DATABASE] {
        let server = MockServer::start_async().await;
        mock_source_database(&server).await;
        let views = mock_dashboard_view(&server).await;
        let page = Page::on(&server).await;
        page.add(&linked(Kind::LinkedGrid, db)).await;
        assert_eq!(only(&views)["name"], "View of Tasks", "{db}");
    }
}

#[tokio::test]
async fn a_linked_dashboard_is_an_empty_dashboard_of_the_database() {
    let server = MockServer::start_async().await;
    mock_source_database(&server).await;
    let views = mock_dashboard_view(&server).await;
    let (database_before, seeds) = mock_database_content(&server).await;
    let page = Page::on(&server).await;
    let (out, doc) = page.add(&linked(Kind::LinkedDashboard, "Tasks")).await;
    assert_eq!(
        only(&views),
        json!({
            "path": format!("/api/workspace/{WS}/page-view/{DOC}/database-view"),
            "parent_view_id": DOC, "database_id": DATABASE,
            "layout": 11, "name": "View of Tasks", "embedded": true,
        })
    );
    assert_empty_dashboard(&database_before, &only(&seeds));
    assert_block(&out, &doc, "dashboard", &json!(DASHBOARD), &json!(DATABASE));
}

#[tokio::test]
async fn the_same_request_is_sent_again_when_the_server_says_retry_later() {
    let server = MockServer::start_async().await;
    let created = mock_creation(&server, "database", 2).await;
    let (out, _) = Page::on(&server).await.add(&args(Kind::List)).await;
    let sent = created.lock().unwrap().clone();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|body| body == &sent[0]));
    assert_eq!(out["created_view_id"], sent[0]["database"]["view_id"]);
}

#[tokio::test]
async fn an_unclear_failure_is_not_sent_again_and_says_how_to_check_and_remove() {
    for (status, body) in [
        (502, "<html>Bad gateway</html>".to_string()),
        (500, json!({"message": "internal"}).to_string()),
        (200, ok(json!({"outcome": "applied"})).to_string()),
    ] {
        let server = MockServer::start_async().await;
        let sent = Bodies::default();
        let keep = sent.clone();
        server
            .mock_async(move |when, then| {
                when.method(POST)
                    .path(format!("/api/workspace/{WS}/v2/page-view/database/default"));
                then.respond_with(move |request| {
                    keep.lock()
                        .unwrap()
                        .push(serde_json::from_slice(request.body_ref()).expect("json"));
                    HttpMockResponse::builder()
                        .status(status)
                        .body(body.clone())
                        .build()
                });
            })
            .await;
        let error = Page::on(&server).await.refuse(&args(Kind::Feed)).await;
        let container = only(&sent)["container_id"].as_str().unwrap().to_string();
        assert!(error.contains("may have been created"), "{error}");
        assert!(error.contains("`appf ls <PATH>`"), "{error}");
        assert!(
            error.contains(&format!("`appf page trash {container}`")),
            "{error}"
        );
    }
}

#[tokio::test]
async fn a_database_that_the_server_refuses_adds_nothing_and_is_not_sent_again() {
    let server = MockServer::start_async().await;
    let create = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/v2/page-view/database/default"));
            then.status(200)
                .json_body(json!({"code": 1012, "message": "not allowed"}));
        })
        .await;
    let error = Page::on(&server).await.refuse(&args(Kind::Chart)).await;
    assert!(error.contains("Nothing was added"), "{error}");
    assert!(error.contains("not allowed"), "{error}");
    create.assert_calls_async(1).await;
}

#[tokio::test]
async fn a_dashboard_that_cannot_be_finished_names_every_page_to_remove() {
    let server = MockServer::start_async().await;
    let created = mock_creation(&server, "database", 0).await;
    let page = Page::on(&server).await;
    let error = page.refuse(&args(Kind::Dashboard)).await;
    let container = only(&created)["container_id"].as_str().unwrap().to_string();
    assert!(
        error.contains(&format!("Remove it with `appf page trash {container}`")),
        "{error}"
    );
    assert!(!error.contains("Nothing was added"), "{error}");

    mock_dashboard_view(&server).await;
    let error = page.refuse(&args(Kind::Dashboard)).await;
    let container = created.lock().unwrap()[1]["container_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        error.contains(&format!(
            "`appf page trash {container}` and `appf page trash {DASHBOARD}`"
        )),
        "{error}"
    );
}

#[tokio::test]
async fn a_new_database_whose_block_is_refused_is_named_with_the_way_to_remove_it() {
    let server = MockServer::start_async().await;
    mock_collab_get(&server, &page_with_one_line()).await;
    let created = mock_creation(&server, "database", 0).await;
    let ctx = ctx_for(&server).await;
    let error = slash::add(&ctx, &args(Kind::List))
        .await
        .expect_err("the block is refused")
        .to_string();
    let sent = only(&created);
    let view = sent["database"]["view_id"].as_str().unwrap();
    let container = sent["container_id"].as_str().unwrap();
    assert!(
        error.contains(&format!("{view} was created, but its block was not added")),
        "{error}"
    );
    assert!(
        error.contains(&format!("Remove it with `appf page trash {container}`")),
        "{error}"
    );
}

const TARGET: &str = "77777777-7777-7777-7777-777777777777";
const OWNED: &str = "88888888-8888-8888-8888-888888888888";
const COPY: &str = "99999999-9999-9999-9999-999999999999";

fn any(value: Value) -> In {
    In::Any(serde_json::from_value(value).expect("any"))
}

fn rows(entries: Value) -> ArrayPrelim {
    ArrayPrelim::from_iter(entries.as_array().unwrap().iter().cloned().map(any))
}

fn database_with_a_dashboard() -> Doc {
    let doc = Doc::new();
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let database = data.insert(&mut txn, "database", empty_map());
    database.insert(&mut txn, "id", DATABASE);
    let metas = database.insert(&mut txn, "metas", empty_map());
    metas.insert(&mut txn, "iid", PRIMARY);
    let views = database.insert(&mut txn, "views", empty_map());
    let primary = views.insert(&mut txn, PRIMARY, empty_map());
    primary.insert(&mut txn, "layout", 0);
    primary.insert(
        &mut txn,
        "row_orders",
        rows(json!([{"id": "r1", "height": 60}, {"id": "r2", "height": 60, "is_deleted": true}])),
    );
    let widget = |view: &str, id: &str| json!({"id": id, "view_id": view, "database_id": DATABASE, "width": 12});
    let dashboard = views.insert(&mut txn, DASHBOARD, empty_map());
    dashboard.insert(&mut txn, "layout", 9);
    let settings = dashboard.insert(&mut txn, "layout_settings", empty_map());
    let setting = settings.insert(&mut txn, "9", empty_map());
    setting.insert(
        &mut txn,
        "rows",
        any(json!([
            {"id": "r:one", "height": 360, "widgets": [widget(OWNED, "w:owned")]},
            {"id": "r:two", "height": 240, "widgets": [widget(PRIMARY, "w:shared")]},
        ])),
    );
    setting.insert(&mut txn, "global_filters", any(json!([])));
    setting.insert(&mut txn, "show_widget_titles", true);
    let owned = views.insert(&mut txn, OWNED, empty_map());
    owned.insert(&mut txn, "layout", 0);
    owned.insert(&mut txn, "name", "Table");
    owned.insert(&mut txn, "dashboard_owner", DASHBOARD);
    let fields = owned.insert(&mut txn, "field_settings", empty_map());
    let name_field = fields.insert(&mut txn, "name", empty_map());
    name_field.insert(&mut txn, "width", 200);
    owned.insert(
        &mut txn,
        "filters",
        rows(json!([{"id": "f1", "field_id": "name"}])),
    );
    owned.insert(
        &mut txn,
        "row_orders",
        rows(json!([
            {"id": "r1", "height": 60},
            {"id": "r2", "height": 60},
            {"id": "r3", "height": 60, "is_deleted": false},
        ])),
    );
    let target = views.insert(&mut txn, TARGET, empty_map());
    target.insert(&mut txn, "layout", 9);
    let copy = views.insert(&mut txn, COPY, empty_map());
    copy.insert(&mut txn, "layout", 0);
    copy.insert(&mut txn, "sorts", ArrayPrelim::from(Vec::<In>::new()));
    drop(txn);
    doc
}

async fn mock_dashboard_to_copy(server: &MockServer) -> (Doc, Bodies, Bodies, Bodies) {
    let extra = json!({"database_id": DATABASE, "embedded": true});
    let owned_extra =
        json!({"database_id": DATABASE, "embedded": true, "dashboard_owner": DASHBOARD});
    let container =
        json!({"database_id": DATABASE, "embedded": true, "is_database_container": true});
    let folder = json!({"view_id": WS, "name": "Workspace", "children": [
        {"view_id": CONTAINER, "name": "Tasks", "layout": 1, "extra": container, "children": [
            {"view_id": PRIMARY, "name": "Grid", "layout": 1, "extra": extra,
             "parent_view_id": CONTAINER, "children": []},
            {"view_id": DASHBOARD, "name": "Dashboard", "layout": 11, "extra": extra,
             "parent_view_id": CONTAINER, "children": []},
            {"view_id": OWNED, "name": "Table", "layout": 5, "extra": owned_extra,
             "parent_view_id": CONTAINER, "children": []},
        ]},
        {"view_id": COPY, "name": "Table", "layout": 1, "extra": extra, "icon": null, "children": []},
    ]});
    mock_json(server, "/workspace/WS/folder", folder).await;
    let views = json!([
        {"view_id": PRIMARY, "name": "Grid", "layout": 1},
        {"view_id": DASHBOARD, "name": "Dashboard", "layout": 11},
        {"view_id": OWNED, "name": "Table", "layout": 5},
    ]);
    mock_json(
        server,
        "/workspace/WS/database",
        json!([{"id": DATABASE, "views": views}]),
    )
    .await;
    let created = Bodies::default();
    let keep = created.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path_matches("/page-view/[^/]+/database-view$");
            then.respond_with(move |request| {
                let mut body: Value = serde_json::from_slice(request.body_ref()).expect("json");
                let path = request.uri().path().to_string();
                body["path"] = json!(path);
                keep.lock().unwrap().push(body);
                let view = if path.contains(DOC) { TARGET } else { COPY };
                answer(ok(json!({"view_id": view})))
            });
        })
        .await;
    let marked = Bodies::default();
    let keep = marked.clone();
    server
        .mock_async(move |when, then| {
            when.method(PATCH)
                .path(format!("/api/workspace/{WS}/page-view/{COPY}"));
            then.respond_with(move |request| {
                keep.lock()
                    .unwrap()
                    .push(serde_json::from_slice(request.body_ref()).expect("json"));
                answer(ok(Value::Null))
            });
        })
        .await;
    let original = database_with_a_dashboard();
    let state = full_state(&original);
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/v1/{WS}/collab/{DATABASE}"))
                .query_param("collab_type", "1");
            then.status(200)
                .json_body(ok(json!({"doc_state": state, "state_vector": []})));
        })
        .await;
    let pushed = Bodies::default();
    let keep = pushed.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST).path(format!(
                "/api/workspace/v1/{WS}/collab/{DATABASE}/web-update"
            ));
            then.respond_with(move |request| {
                keep.lock()
                    .unwrap()
                    .push(serde_json::from_slice(request.body_ref()).expect("json"));
                answer(ok(Value::Null))
            });
        })
        .await;
    (original, created, marked, pushed)
}

fn views_in(doc: &Doc) -> Value {
    let data = doc.get_or_insert_map("data");
    let stored = serde_json::to_value(data.to_json(&doc.transact())).expect("json");
    stored["database"]["views"].clone()
}

fn stored_views(before: &Doc, pushed: &Value) -> Value {
    let mut pushed = pushed.clone();
    pushed["collab_type"] = json!(0);
    views_in(&apply_pushed(before, &pushed))
}

#[tokio::test]
async fn a_linked_dashboard_of_a_dashboard_starts_as_a_copy_with_its_own_copies_of_the_views_it_owns(
) {
    let server = MockServer::start_async().await;
    let (before, created, marked, pushed) = mock_dashboard_to_copy(&server).await;
    let page = Page::on(&server).await;
    let (out, doc) = page.add(&linked(Kind::LinkedDashboard, DASHBOARD)).await;
    let created = created.lock().unwrap().clone();
    assert_eq!(
        created,
        [
            json!({
                "path": format!("/api/workspace/{WS}/page-view/{DOC}/database-view"),
                "parent_view_id": DOC, "database_id": DATABASE,
                "layout": 11, "name": "View of Tasks", "embedded": true,
            }),
            json!({
                "path": format!("/api/workspace/{WS}/page-view/{OWNED}/database-view"),
                "parent_view_id": CONTAINER, "prev_view_id": OWNED, "database_id": DATABASE,
                "layout": 1, "name": "Table", "embedded": true,
            }),
        ]
    );
    let views = stored_views(&before, &only(&pushed));
    let copied_widget =
        json!({"id": "w:owned", "view_id": COPY, "database_id": DATABASE, "width": 12});
    let shared_widget =
        json!({"id": "w:shared", "view_id": PRIMARY, "database_id": DATABASE, "width": 12});
    assert_eq!(
        views[TARGET]["layout_settings"]["9"],
        json!({
            "rows": [
                {"id": "r:one", "height": 360, "widgets": [copied_widget]},
                {"id": "r:two", "height": 240, "widgets": [shared_widget]},
            ],
            "global_filters": [],
            "show_widget_titles": true,
        })
    );
    assert_eq!(views[DASHBOARD], views_in(&before)[DASHBOARD]);
    let copy = &views[COPY];
    assert_eq!(copy["dashboard_owner"], TARGET);
    assert_eq!(copy["layout"], 0);
    assert_eq!(copy["field_settings"], views[OWNED]["field_settings"]);
    assert_eq!(copy["filters"], views[OWNED]["filters"]);
    assert_eq!(
        copy["row_orders"],
        json!([{"id": "r1", "height": 60}, {"id": "r3", "height": 60, "is_deleted": false}])
    );
    assert!(copy.get("sorts").is_none(), "{copy}");
    assert_eq!(
        only(&marked),
        json!({
            "name": "Table",
            "extra": {"database_id": DATABASE, "embedded": true, "dashboard_owner": TARGET},
        })
    );
    assert_block(&out, &doc, "dashboard", &json!(TARGET), &json!(DATABASE));
}

#[tokio::test]
async fn a_linked_dashboard_of_the_database_itself_still_starts_empty() {
    let server = MockServer::start_async().await;
    let (before, created, marked, pushed) = mock_dashboard_to_copy(&server).await;
    let page = Page::on(&server).await;
    page.add(&linked(Kind::LinkedDashboard, "Tasks")).await;
    assert_eq!(created.lock().unwrap().len(), 1);
    assert!(marked.lock().unwrap().is_empty());
    let views = stored_views(&before, &only(&pushed));
    assert_eq!(
        views[TARGET]["layout_settings"],
        json!({"9": {"rows": [], "global_filters": []}})
    );
}
