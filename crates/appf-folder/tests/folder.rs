use appf_core::{AppFlowyClient, Ctx};
use std::sync::{Arc, Mutex};

use appf_folder::{
    create_page, created_lines, info_lines, layout_word, ls, page_create, page_delete,
    page_duplicate, page_info_value, page_move, page_rename, page_restore, page_restore_all,
    page_trash, search, space_list, trash_list, tree, Layout,
};
use httpmock::prelude::*;
use httpmock::HttpMockResponse;
use serde_json::{json, Value};

const WS: &str = "a0000001-0000-4000-8000-000000000001";
const SPACE: &str = "a0000004-0000-4000-8000-000000000004";
const PAGE: &str = "a0000005-0000-4000-8000-000000000005";
const OTHER: &str = "a0000006-0000-4000-8000-000000000006";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("t".into())).await;
    Ctx::for_test(client, true, Some(WS.into()))
}

fn ok(data: serde_json::Value) -> serde_json::Value {
    json!({"code": 0, "message": "ok", "data": data})
}

fn folder(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/folder"));
        then.status(200).json_body(ok(json!({
            "view_id": WS, "name": "Workspace", "layout": 0,
            "children": [
                {"view_id": SPACE, "name": "General", "is_space": true, "layout": 0, "children": [
                    {"view_id": PAGE, "name": "Notes", "layout": 0, "children": [
                        {"view_id": OTHER, "name": "Deep", "layout": 1, "children": []}
                    ]}
                ]}
            ]
        })));
    });
}

#[test]
fn layout_words() {
    assert_eq!(layout_word(&json!({"is_space": true})), "space");
    assert_eq!(layout_word(&json!({"extra": {"is_space": true}})), "space");
    assert_eq!(layout_word(&json!({})), "page");
    assert_eq!(layout_word(&json!({"layout": 2})), "board");
    assert_eq!(layout_word(&json!({"layout": 4})), "chat");
    assert_eq!(layout_word(&json!({"layout": 5})), "chart");
    assert_eq!(layout_word(&json!({"layout": 11})), "dashboard");
    assert_eq!(layout_word(&json!({"layout": 99})), "layout99");
}

#[tokio::test]
async fn read_commands_resolve_paths() {
    let server = MockServer::start_async().await;
    folder(&server);
    let c = ctx(&server).await;
    ls(&c, None).await.unwrap();
    ls(&c, Some("general/notes")).await.unwrap();
    tree(&c, Some("General"), Some(1)).await.unwrap();
    let permissions = server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/spaces"));
        then.status(200).json_body(ok(json!({"spaces": [
            {"space_id": SPACE, "permission": {"visibility": "custom"}}
        ]})));
    });
    space_list(&c).await.unwrap();
    permissions.assert();
    assert!(ls(&c, Some("General/Nope")).await.is_err());
}

#[tokio::test]
async fn search_sends_query_and_limit() {
    let server = MockServer::start_async().await;
    let m = server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/search/{WS}"))
            .query_param("query", "hello")
            .query_param("limit", "3");
        then.status(200)
            .json_body(ok(json!([{"object_id": PAGE, "preview": "hi"}])));
    });
    search(&ctx(&server).await, "hello", 3).await.unwrap();
    m.assert();
}

type Bodies = Arc<Mutex<Vec<Value>>>;

fn answer(body: Value) -> HttpMockResponse {
    HttpMockResponse::builder()
        .status(200)
        .header("content-type", "application/json")
        .body(body.to_string())
        .build()
}

async fn mock_parent(server: &MockServer, parent: &'static str, layout: i64, space: bool) {
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/view/{parent}"));
            then.status(200).json_body(ok(json!({
                "view_id": parent, "name": "Parent", "layout": layout, "is_space": space,
                "children": [
                    {"view_id": PAGE, "name": "Notes", "layout": 0},
                    {"view_id": OTHER, "name": "Deep", "layout": 1},
                ],
            })));
        })
        .await;
}

async fn mock_creation(server: &MockServer, what: &str) -> Bodies {
    let bodies = Bodies::default();
    let keep = bodies.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST)
                .path(format!("/api/workspace/{WS}/v2/page-view/{what}/default"));
            then.respond_with(move |request| {
                let body: Value = serde_json::from_slice(request.body_ref()).expect("json");
                keep.lock().unwrap().push(body.clone());
                let page = body.get("container_id").unwrap_or(&body["view_id"]);
                answer(ok(json!({
                    "request_id": body["request_id"], "outcome": "applied",
                    "result": {"view_id": page},
                })))
            });
        })
        .await;
    bodies
}

fn only(bodies: &Bodies) -> Value {
    let sent = bodies.lock().unwrap();
    assert_eq!(sent.len(), 1, "{sent:?}");
    sent[0].clone()
}

#[tokio::test]
async fn create_of_a_grid_prints_the_page_id_the_sidebar_shows_then_its_view_and_database() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, SPACE, 0, true).await;
    let sent = mock_creation(&server, "database").await;
    let made = create_page(&ctx(&server).await, "General", "New", Layout::Grid, None)
        .await
        .unwrap();
    let body = only(&sent);
    let (page, view, database) = (
        body["container_id"].as_str().unwrap(),
        body["database"]["view_id"].as_str().unwrap(),
        body["database"]["database_id"].as_str().unwrap(),
    );
    assert_eq!(made["view_id"], page);
    assert_eq!(made["database_view_id"], view);
    assert_eq!(made["database_id"], database);
    assert_eq!(
        created_lines(&made),
        [
            page.to_string(),
            format!("view {view}"),
            format!("database {database}")
        ]
    );
    assert_eq!(body["parent_view_id"], SPACE);
    assert_eq!(body["name"], "New");
    assert_eq!(body["database"]["name"], "Grid");
    assert_eq!(body["database"]["layout"], 0);
    assert_eq!(
        body["database"]["initial_row_ids"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn create_of_a_grid_under_a_space_sends_a_container_that_is_not_embedded() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, SPACE, 0, true).await;
    let sent = mock_creation(&server, "database").await;
    create_page(&ctx(&server).await, SPACE, "New", Layout::Board, None)
        .await
        .unwrap();
    assert_eq!(only(&sent)["database"]["embedded"], false);
}

#[tokio::test]
async fn create_of_a_board_under_a_document_page_is_embedded_as_the_web_app_makes_it() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, PAGE, 0, false).await;
    let sent = mock_creation(&server, "database").await;
    create_page(&ctx(&server).await, PAGE, "New", Layout::Board, None)
        .await
        .unwrap();
    let body = only(&sent);
    assert_eq!(body["database"]["embedded"], true);
    assert_eq!(body["database"]["layout"], 1);
}

#[tokio::test]
async fn create_of_a_grid_asks_for_the_first_place() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, SPACE, 0, true).await;
    let sent = mock_creation(&server, "database").await;
    create_page(&ctx(&server).await, SPACE, "New", Layout::Grid, None)
        .await
        .unwrap();
    assert_eq!(only(&sent)["position"], json!({"kind": "start"}));
}

#[tokio::test]
async fn create_of_a_document_asks_for_the_first_place_and_prints_its_id() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, SPACE, 0, true).await;
    let sent = mock_creation(&server, "document").await;
    let made = create_page(
        &ctx(&server).await,
        "General",
        "New",
        Layout::Document,
        None,
    )
    .await
    .unwrap();
    let body = only(&sent);
    assert_eq!(body["position"], json!({"kind": "start"}));
    assert_eq!(body["parent_view_id"], SPACE);
    assert_eq!(body["name"], "New");
    assert_eq!(made["view_id"], body["view_id"]);
    assert_eq!(
        created_lines(&made),
        [body["view_id"].as_str().unwrap().to_string()]
    );
}

#[tokio::test]
async fn create_with_after_asks_for_the_place_after_that_sibling() {
    for (layout, what) in [(Layout::Document, "document"), (Layout::Grid, "database")] {
        let server = MockServer::start_async().await;
        folder(&server);
        mock_parent(&server, SPACE, 0, true).await;
        let sent = mock_creation(&server, what).await;
        create_page(&ctx(&server).await, SPACE, "New", layout, Some(PAGE))
            .await
            .unwrap();
        assert_eq!(
            only(&sent)["position"],
            json!({"kind": "after", "view_id": PAGE})
        );
    }
}

#[tokio::test]
async fn create_with_after_a_page_that_is_not_right_under_the_parent_is_refused() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, PAGE, 0, false).await;
    let sent = mock_creation(&server, "document").await;
    let error = create_page(
        &ctx(&server).await,
        PAGE,
        "New",
        Layout::Document,
        Some(SPACE),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("not a page right under"), "{error}");
    assert!(sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn create_with_after_a_bare_name_finds_that_page_among_the_parents_children() {
    for name in ["Deep", "deep"] {
        let server = MockServer::start_async().await;
        folder(&server);
        mock_parent(&server, SPACE, 0, true).await;
        let sent = mock_creation(&server, "document").await;
        let made = create_page(
            &ctx(&server).await,
            SPACE,
            "New",
            Layout::Document,
            Some(name),
        )
        .await
        .unwrap();
        assert_eq!(
            only(&sent)["position"],
            json!({"kind": "after", "view_id": OTHER})
        );
        assert_eq!(made["prev_view_id"], json!(OTHER));
    }
}

#[tokio::test]
async fn create_with_after_a_name_no_child_of_the_parent_has_lists_the_parents_children() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, SPACE, 0, true).await;
    let sent = mock_creation(&server, "document").await;
    let error = create_page(
        &ctx(&server).await,
        SPACE,
        "New",
        Layout::Document,
        Some("Gone"),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.starts_with("No 'Gone' under Parent."), "{error}");
    assert!(error.contains("Notes, Deep"), "{error}");
    assert!(sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn move_with_after_a_bare_name_finds_that_page_among_the_new_parents_children() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, SPACE, 0, true).await;
    let mv = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}/move"))
            .json_body(json!({"new_parent_view_id": SPACE, "prev_view_id": OTHER}));
        then.status(200).json_body(ok(json!(null)));
    });
    page_move(&ctx(&server).await, PAGE, "General", Some("Deep"))
        .await
        .unwrap();
    mv.assert();
}

#[tokio::test]
async fn move_with_after_a_page_that_is_not_right_under_the_new_parent_is_refused() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, PAGE, 0, false).await;
    let mv = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view/{OTHER}/move"));
        then.status(200).json_body(ok(json!(null)));
    });
    let error = page_move(&ctx(&server).await, OTHER, PAGE, Some(SPACE))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("not a page right under"), "{error}");
    assert_eq!(mv.calls(), 0);
}

#[tokio::test]
async fn create_under_workspace_root_is_refused() {
    let server = MockServer::start_async().await;
    let err = page_create(&ctx(&server).await, WS, "New", Layout::Document, None).await;
    assert!(err.is_err());
}

#[tokio::test]
async fn rename_move_trash_restore_duplicate_shapes() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, SPACE, 0, true).await;
    let base = format!("/api/workspace/{WS}/page-view/{PAGE}");
    let rename = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{base}/update-name"))
            .json_body(json!({"name": "Renamed"}));
        then.status(200).json_body(ok(json!(null)));
    });
    let mv = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{base}/move"))
            .json_body(json!({"new_parent_view_id": SPACE, "prev_view_id": OTHER}));
        then.status(200).json_body(ok(json!(null)));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/view/{PAGE}"));
        then.status(200)
            .json_body(ok(json!({"view_id": PAGE, "name": "Page", "layout": 0})));
    });
    let trash = server.mock(|when, then| {
        when.method(POST).path(format!("{base}/move-to-trash"));
        then.status(200).json_body(ok(json!(null)));
    });
    let restore = server.mock(|when, then| {
        when.method(POST).path(format!("{base}/restore-from-trash"));
        then.status(200).json_body(ok(json!(null)));
    });
    let dup = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{base}/duplicate"))
            .json_body(json!({"suffix": " 2"}));
        then.status(200).json_body(ok(json!(null)));
    });
    let c = ctx(&server).await;
    page_rename(&c, PAGE, "Renamed").await.unwrap();
    page_move(&c, PAGE, "General", Some(OTHER)).await.unwrap();
    page_trash(&c, PAGE).await.unwrap();
    page_restore(&c, PAGE).await.unwrap();
    page_duplicate(&c, PAGE, Some(" 2")).await.unwrap();
    for m in [rename, mv, trash, restore, dup] {
        m.assert();
    }
}

#[tokio::test]
async fn rename_sends_only_the_name_to_the_name_endpoint_so_the_icon_and_cover_stay() {
    let server = MockServer::start_async().await;
    folder(&server);
    let base = format!("/api/workspace/{WS}/page-view/{PAGE}");
    let whole_page = server.mock(|when, then| {
        when.method(PATCH).path(&base);
        then.status(200).json_body(ok(json!(null)));
    });
    let name_only = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{base}/update-name"))
            .json_body(json!({"name": "Renamed"}));
        then.status(200).json_body(ok(json!(null)));
    });
    page_rename(&ctx(&server).await, PAGE, "Renamed")
        .await
        .unwrap();
    name_only.assert();
    whole_page.assert_calls(0);
}

#[tokio::test]
async fn move_by_paths_reports_the_first_wrong_argument_and_writes_nothing() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, SPACE, 0, true).await;
    let mv = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}/move"));
        then.status(200).json_body(ok(json!(null)));
    });
    let c = ctx(&server).await;
    let refused = |page: &'static str, parent: &'static str, after: &'static str| {
        let c = &c;
        async move {
            page_move(c, page, parent, Some(after))
                .await
                .unwrap_err()
                .to_string()
        }
    };
    let message = refused("General/Nope", "Missing", "Gone").await;
    assert!(message.starts_with("No 'Nope' under General."), "{message}");
    let message = refused("General/Notes", "Missing", "Gone").await;
    assert!(
        message.starts_with("No 'Missing' under Workspace."),
        "{message}"
    );
    let message = refused("General/Notes", WS, "Gone").await;
    assert!(
        message.contains("The new parent must be a space or a page"),
        "{message}"
    );
    let message = refused("General/Notes", "General", "Gone").await;
    assert!(
        message.starts_with("No 'Gone' under Parent. Children: Notes, Deep"),
        "{message}"
    );
    assert_eq!(mv.calls(), 0);
}

#[tokio::test]
async fn move_by_paths_sends_the_ids_the_three_paths_resolve_to() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/folder"));
        then.status(200).json_body(ok(json!({
            "view_id": WS, "name": "Workspace", "layout": 0,
            "children": [
                {"view_id": SPACE, "name": "General", "is_space": true, "layout": 0, "children": [
                    {"view_id": PAGE, "name": "Notes", "layout": 0, "children": []},
                    {"view_id": OTHER, "name": "First", "layout": 0, "children": []}
                ]}
            ]
        })));
    });
    mock_parent(&server, SPACE, 0, true).await;
    let mv = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}/move"))
            .json_body(json!({"new_parent_view_id": SPACE, "prev_view_id": OTHER}));
        then.status(200).json_body(ok(json!(null)));
    });
    let c = ctx(&server).await;
    page_move(&c, "General/Notes", "General", Some("General/First"))
        .await
        .unwrap();
    mv.assert();
}

#[tokio::test]
async fn delete_needs_yes_and_a_trashed_page() {
    let server = MockServer::start_async().await;
    let list = server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/trash"));
        then.status(200).json_body(ok(
            json!({"views": [{"view_id": PAGE, "name": "x", "deleted_at": "2026-01-01"}]}),
        ));
    });
    let del = server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("/api/workspace/{WS}/trash/{PAGE}"));
        then.status(200).json_body(ok(json!(null)));
    });
    let c = ctx(&server).await;
    assert!(page_delete(&c, PAGE, false).await.is_err());
    assert_eq!(del.calls(), 0);
    assert!(page_delete(&c, OTHER, true).await.is_err());
    assert_eq!(del.calls(), 0);
    page_delete(&c, PAGE, true).await.unwrap();
    del.assert();
    trash_list(&c).await.unwrap();
    assert!(list.calls() >= 2);
}

#[tokio::test]
async fn restore_all_takes_everything_out_of_the_trash_in_one_request() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/trash"));
        then.status(200).json_body(ok(json!({"views": [
            {"view_id": PAGE, "name": "Notes", "deleted_at": "2026-01-01"},
            {"view_id": OTHER, "name": "Deep", "deleted_at": "2026-01-02"}
        ]})));
    });
    let all = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/restore-all-pages-from-trash"));
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok"}));
    });
    let c = ctx(&server).await;
    page_restore_all(&c).await.unwrap();
    all.assert();
}

#[tokio::test]
async fn restore_all_with_an_empty_trash_sends_nothing() {
    let server = MockServer::start_async().await;
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/trash"));
        then.status(200).json_body(ok(json!({"views": []})));
    });
    let all = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/restore-all-pages-from-trash"));
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok"}));
    });
    let c = ctx(&server).await;
    page_restore_all(&c).await.unwrap();
    assert_eq!(all.calls(), 0);
}

#[tokio::test]
async fn page_info_counts_the_children_in_the_folder_when_the_server_sends_none() {
    let server = MockServer::start_async().await;
    folder(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}"));
        then.status(200).json_body(ok(json!({"view": {
            "view_id": PAGE, "name": "Notes", "layout": 0, "parent_view_id": SPACE,
            "has_children": true, "children": [],
        }})));
    });
    let view = page_info_value(&ctx(&server).await, "General/Notes")
        .await
        .unwrap();
    assert_eq!(view["children"][0]["view_id"], OTHER);
    assert_eq!(view["children"][0]["name"], "Deep");
    assert!(info_lines(&view).contains(&"children:    1".to_string()));
}

async fn guest_of_a_page(server: &MockServer, access_level: i64) -> Ctx {
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/view/{PAGE}"));
            then.status(403)
                .json_body(json!({"code": 1012, "message": "not through the regular endpoint"}));
        })
        .await;
    server
        .mock_async(move |when, then| {
            when.method(GET)
                .path(format!("/api/sharing/workspace/{WS}/view/{WS}"));
            then.status(200)
                .json_body(ok(json!({"view_id": WS, "children": [
                    {"view_id": PAGE, "name": "Notes", "layout": 0, "access_level": access_level,
                     "children": [{"view_id": OTHER, "name": "Deep", "layout": 1}]},
                ]})));
        })
        .await;
    ctx(server).await
}

#[tokio::test]
async fn a_guest_who_can_edit_a_page_creates_a_page_under_it() {
    let server = MockServer::start_async().await;
    let guest = guest_of_a_page(&server, 30).await;
    let sent = mock_creation(&server, "document").await;
    create_page(&guest, PAGE, "New", Layout::Document, Some(OTHER))
        .await
        .unwrap();
    assert_eq!(
        only(&sent)["position"],
        json!({"kind": "after", "view_id": OTHER})
    );
}

#[tokio::test]
async fn a_guest_who_can_only_view_or_comment_creates_no_page_and_is_told_why() {
    for access_level in [10, 20] {
        let server = MockServer::start_async().await;
        let guest = guest_of_a_page(&server, access_level).await;
        let sent = mock_creation(&server, "document").await;
        let refused = create_page(&guest, PAGE, "New", Layout::Document, None)
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains("not to edit"), "{refused}");
        assert!(sent.lock().unwrap().is_empty());
    }
}

async fn move_refused(c: &Ctx, page: &str, parent: &str, after: Option<&str>) -> String {
    page_move(c, page, parent, after)
        .await
        .expect_err("refused")
        .to_string()
}

#[tokio::test]
async fn a_page_goes_neither_into_itself_nor_into_a_page_inside_it_nor_after_itself() {
    let server = MockServer::start_async().await;
    folder(&server);
    mock_parent(&server, SPACE, 0, true).await;
    let mv = server.mock(|when, then| {
        when.method(POST).path_includes("/move");
        then.status(200).json_body(ok(json!(null)));
    });
    let c = ctx(&server).await;
    assert_eq!(
        move_refused(&c, PAGE, PAGE, None).await,
        "invalid parameters: A page cannot go into itself. Nothing was changed."
    );
    let inside = move_refused(&c, PAGE, OTHER, None).await;
    assert!(
        inside.contains("a page cannot go into a page inside it. Nothing was changed."),
        "{inside}"
    );
    assert_eq!(
        move_refused(&c, PAGE, "General", Some(PAGE)).await,
        "invalid parameters: A page cannot go after itself. Nothing was changed."
    );
    mv.assert_calls(0);
}

#[tokio::test]
async fn trash_refuses_an_id_that_is_no_page_and_names_the_view_of_a_database() {
    const DATABASE: &str = "a0000007-0000-4000-8000-000000000007";
    const NOTHING: &str = "a0000008-0000-4000-8000-000000000008";
    let server = MockServer::start_async().await;
    folder(&server);
    for id in [DATABASE, NOTHING] {
        server.mock(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/view/{id}"));
            then.status(200)
                .json_body(json!({"code": -2, "message": "Record not found:view not found"}));
        });
    }
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/database"));
        then.status(200).json_body(ok(json!([
            {"id": DATABASE, "views": [{"view_id": OTHER, "name": "Grid", "layout": 1}]}
        ])));
    });
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/trash"));
        then.status(200).json_body(ok(json!({"views": []})));
    });
    let trash = server.mock(|when, then| {
        when.method(POST).path_includes("/move-to-trash");
        then.status(200).json_body(ok(json!(null)));
    });
    let c = ctx(&server).await;
    let database = page_trash(&c, DATABASE).await.unwrap_err().to_string();
    assert!(
        database.contains("is the id of a database, not of a page") && database.contains(OTHER),
        "{database}"
    );
    let nothing = page_trash(&c, NOTHING).await.unwrap_err().to_string();
    assert!(
        nothing.contains(&format!("There is no page {NOTHING} in this workspace")),
        "{nothing}"
    );
    trash.assert_calls(0);
}

#[tokio::test]
async fn trash_says_when_a_page_is_in_the_trash_or_cannot_be_opened() {
    const CLOSED: &str = "a0000009-0000-4000-8000-000000000009";
    let server = MockServer::start_async().await;
    folder(&server);
    for (id, code) in [(OTHER, -2), (CLOSED, 1012)] {
        server.mock(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/{WS}/view/{id}"));
            then.status(200)
                .json_body(json!({"code": code, "message": "raw words of the server"}));
        });
    }
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/trash"));
        then.status(200)
            .json_body(ok(json!({"views": [{"view_id": OTHER, "name": "Old"}]})));
    });
    let trash = server.mock(|when, then| {
        when.method(POST).path_includes("/move-to-trash");
        then.status(200).json_body(ok(json!(null)));
    });
    let c = ctx(&server).await;
    let twice = page_trash(&c, OTHER).await.unwrap_err().to_string();
    assert!(twice.contains("is already in the trash"), "{twice}");
    let closed = page_trash(&c, CLOSED).await.unwrap_err().to_string();
    assert!(
        closed.contains("inside a page that is in the trash") && !closed.contains("raw words"),
        "{closed}"
    );
    trash.assert_calls(0);
}

#[tokio::test]
async fn trash_does_not_say_that_a_page_is_missing_when_the_trash_cannot_be_read() {
    let server = MockServer::start_async().await;
    folder(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/view/{OTHER}"));
        then.status(200)
            .json_body(json!({"code": -2, "message": "Record not found:view not found"}));
    });
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/trash"));
        then.status(200)
            .json_body(json!({"code": 1012, "message": "not allowed"}));
    });
    let c = ctx(&server).await;
    let said = page_trash(&c, OTHER).await.unwrap_err().to_string();
    assert!(
        said.contains("It is in the trash or inside a page") && !said.contains("There is no page"),
        "{said}"
    );
}

fn folder_with_an_empty_page(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path(format!("/api/workspace/{WS}/folder"));
        then.status(200).json_body(ok(json!({
            "view_id": WS, "name": "Workspace", "layout": 0, "children": [
                {"view_id": PAGE, "name": "Notes", "layout": 0, "children": []}
            ]
        })));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/page-view/{PAGE}"));
        then.status(200).json_body(ok(json!({"view": {
            "view_id": PAGE, "name": "Notes", "layout": 0, "has_children": true, "children": [],
        }})));
    });
}

#[tokio::test]
async fn page_info_does_not_count_subpages_that_are_in_the_trash() {
    let server = MockServer::start_async().await;
    folder_with_an_empty_page(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/workspace/{WS}/view/{PAGE}"));
        then.status(200).json_body(ok(json!({
            "view_id": PAGE, "name": "Notes", "layout": 0, "has_children": true, "children": [],
        })));
    });
    let view = page_info_value(&ctx(&server).await, PAGE).await.unwrap();
    assert_eq!(view["has_children"], false);
    assert!(info_lines(&view).contains(&"children:    0".to_string()));
}

#[tokio::test]
async fn page_info_says_so_when_the_subpages_cannot_be_read() {
    let server = MockServer::start_async().await;
    folder_with_an_empty_page(&server);
    let view = page_info_value(&ctx(&server).await, PAGE).await.unwrap();
    assert!(
        info_lines(&view).contains(&"children:    some, but they could not be read".to_string()),
        "{:?}",
        info_lines(&view)
    );
}
