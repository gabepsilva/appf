use appf_core::{AppFlowyClient, Ctx};
use appf_folder::{
    info_lines, layout_word, ls, page_create, page_delete, page_duplicate, page_info_value,
    page_move, page_rename, page_restore, page_restore_all, page_trash, search, space_list,
    trash_list, tree, Layout,
};
use httpmock::prelude::*;
use serde_json::json;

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

#[tokio::test]
async fn create_sends_parent_name_layout() {
    let server = MockServer::start_async().await;
    folder(&server);
    let m = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/workspace/{WS}/page-view"))
            .json_body(json!({"parent_view_id": SPACE, "name": "New", "layout": 1}));
        then.status(200)
            .json_body(ok(json!({"view_id": PAGE, "database_id": OTHER})));
    });
    page_create(&ctx(&server).await, "General", "New", Layout::Grid)
        .await
        .unwrap();
    m.assert();
}

#[tokio::test]
async fn create_under_workspace_root_is_refused() {
    let server = MockServer::start_async().await;
    let err = page_create(&ctx(&server).await, WS, "New", Layout::Document).await;
    assert!(err.is_err());
}

#[tokio::test]
async fn rename_move_trash_restore_duplicate_shapes() {
    let server = MockServer::start_async().await;
    folder(&server);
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
        message.starts_with("No 'Gone' under Workspace."),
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
