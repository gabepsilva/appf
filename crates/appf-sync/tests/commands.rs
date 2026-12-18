use std::path::Path;

use appf_sync::{cmd_export, cmd_import};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{Array, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

mod common;

use common::{ctx, ok, warnings_about_the_files};

const PARENT: &str = "11111111-2222-3333-4444-555555555555";

fn collab_update(texts: &[&str]) -> Vec<u8> {
    let doc = Doc::new();
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = data.insert(&mut txn, "document", MapPrelim::default());
    document.insert(&mut txn, "page_id", "root");
    let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
    let block = |txn: &mut yrs::TransactionMut, id: &str, ty: &str, text: Option<&str>| {
        let b = blocks.insert(txn, id, MapPrelim::default());
        b.insert(txn, "ty", ty);
        b.insert(txn, "data", "{}");
        b.insert(txn, "children", format!("c_{id}"));
        if let Some(t) = text {
            b.insert(txn, "external_id", t);
        }
    };
    block(&mut txn, "root", "page", None);
    let ids: Vec<String> = (0..texts.len()).map(|i| format!("b{i}")).collect();
    for id in &ids {
        block(&mut txn, id, "paragraph", Some(&format!("t_{id}")));
    }
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let root_children = children.insert(&mut txn, "c_root", ArrayPrelim::default());
    for id in &ids {
        root_children.push_back(&mut txn, id.as_str());
        children.insert(&mut txn, format!("c_{id}"), ArrayPrelim::default());
    }
    let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
    for (id, text) in ids.iter().zip(texts) {
        text_map.insert(&mut txn, format!("t_{id}"), TextPrelim::new(*text));
    }
    drop(txn);
    let update = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    update
}

fn page_view(texts: &[&str]) -> Value {
    let bytes: Vec<u64> = collab_update(texts).iter().map(|b| u64::from(*b)).collect();
    ok(json!({"data": {"encoded_collab": bytes}}))
}

fn folder(children: Value) -> Value {
    ok(json!({"view_id": "ws", "name": "", "children": children}))
}

#[tokio::test]
async fn export_leaf_page_writes_one_markdown_file() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": "space", "name": "General", "is_space": true, "layout": 0, "children": [
                    {"view_id": "00000000-0000-4000-8000-0000000000a1", "name": "Note", "layout": 0, "children": []}
                ]}
            ])));
        })
        .await;
    let view = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/workspace/ws/page-view/00000000-0000-4000-8000-0000000000a1");
            then.status(200).json_body(page_view(&["Hello there"]));
        })
        .await;

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("note");
    let ctx = ctx(&server).await;
    let summary = cmd_export(&ctx, "ws", Some("general/note"), out.to_str().unwrap())
        .await
        .unwrap();

    view.assert_async().await;
    assert!(!summary.tree);
    assert_eq!(summary.path, dir.path().join("note.md"));
    let text = std::fs::read_to_string(&summary.path).unwrap();
    assert!(text.starts_with("# Note"), "{text}");
    assert!(text.contains("Hello there"), "{text}");
    assert_eq!(summary.to_json()["written"], 1);
}

async fn note_server() -> MockServer {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": "space", "name": "General", "is_space": true, "layout": 0, "children": [
                    {"view_id": "00000000-0000-4000-8000-0000000000a1", "name": "Note", "layout": 0, "children": []}
                ]}
            ])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/workspace/ws/page-view/00000000-0000-4000-8000-0000000000a1");
            then.status(200).json_body(page_view(&["Hello there"]));
        })
        .await;
    server
}

#[tokio::test]
async fn export_of_a_leaf_page_to_a_destination_with_a_trailing_slash_makes_that_folder() {
    let server = note_server().await;
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(&server).await;
    for (dest, wanted) in [("out/", "out/Note.md"), ("a/b/", "a/b/Note.md")] {
        let dest = format!("{}/{dest}", dir.path().display());
        let summary = cmd_export(&ctx, "ws", Some("general/note"), &dest)
            .await
            .unwrap();
        assert_eq!(summary.path, dir.path().join(wanted));
        let text = std::fs::read_to_string(&summary.path).unwrap();
        assert!(text.contains("Hello there"), "{text}");
    }
    assert!(!dir.path().join("out.md").exists());
    assert!(!dir.path().join("a/b.md").exists());
}

#[tokio::test]
async fn export_of_a_leaf_page_refuses_a_trailing_slash_after_a_plain_file() {
    let server = note_server().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("out"), "old").unwrap();
    let ctx = ctx(&server).await;
    let dest = format!("{}/out/", dir.path().display());
    let error = cmd_export(&ctx, "ws", Some("general/note"), &dest)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("not a folder"), "{error}");
    assert!(!dir.path().join("out.md").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("out")).unwrap(),
        "old"
    );
}

#[tokio::test]
async fn export_tree_skips_non_documents_and_reports_failures() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": "space", "name": "Work", "is_space": true, "layout": 0, "children": [
                    {"view_id": "00000000-0000-4000-8000-00000000000a", "name": "Alpha", "layout": 0, "children": [
                        {"view_id": "00000000-0000-4000-8000-00000000000c", "name": "Child", "layout": 0, "children": []}
                    ]},
                    {"view_id": "g", "name": "Tasks", "layout": 1, "children": []},
                    {"view_id": "00000000-0000-4000-8000-00000000000b", "name": "Broken", "layout": 0, "children": []}
                ]}
            ])));
        })
        .await;
    for (id, text) in [
        ("00000000-0000-4000-8000-00000000000a", "alpha body"),
        ("00000000-0000-4000-8000-00000000000c", "child body"),
    ] {
        server
            .mock_async(|when, then| {
                when.method(GET)
                    .path(format!("/api/workspace/ws/page-view/{id}"));
                then.status(200).json_body(page_view(&[text]));
            })
            .await;
    }
    let broken = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/workspace/ws/page-view/00000000-0000-4000-8000-00000000000b");
            then.status(404)
                .json_body(json!({"code": -2, "message": "Collab not found"}));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/workspace/v1/ws/collab/00000000-0000-4000-8000-00000000000b");
            then.status(404)
                .json_body(json!({"code": -2, "message": "Collab not found"}));
        })
        .await;
    let grid = server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/page-view/g");
            then.status(500);
        })
        .await;

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("backup");
    let ctx = ctx(&server).await;
    let summary = cmd_export(&ctx, "ws", Some("Work"), out.to_str().unwrap())
        .await
        .unwrap();

    assert!(summary.tree);
    assert_eq!(summary.written.len(), 2, "{summary:?}");
    assert_eq!(summary.skipped.len(), 1, "{summary:?}");
    assert_eq!(summary.failed.len(), 1, "{summary:?}");
    assert!(summary.failed[0].contains("Broken"));
    assert_eq!(grid.calls_async().await, 0, "a grid is never fetched");
    assert!(broken.calls_async().await >= 1);
    let readme = std::fs::read_to_string(out.join("Work/Alpha/README.md")).unwrap();
    assert!(readme.contains("alpha body"));
    let child = std::fs::read_to_string(out.join("Work/Alpha/Child.md")).unwrap();
    assert!(child.contains("child body"));
    let json = summary.to_json();
    assert_eq!(json["written"], 2);
    assert_eq!(json["skipped"], 1);
    assert_eq!(json["failed"], 1);
}

#[tokio::test]
async fn export_tree_refuses_a_non_empty_destination() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": "space", "name": "Work", "is_space": true, "children": [
                    {"view_id": "a", "name": "Alpha", "layout": 0, "children": []}
                ]}
            ])));
        })
        .await;
    let pages = server
        .mock_async(|when, then| {
            when.method(GET).path_includes("/page-view/");
            then.status(200).json_body(page_view(&["x"]));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keep.txt"), "mine").unwrap();
    let ctx = ctx(&server).await;
    let err = cmd_export(&ctx, "ws", None, dir.path().to_str().unwrap())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not empty"), "{err}");
    assert_eq!(pages.calls_async().await, 0);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("keep.txt")).unwrap(),
        "mine"
    );
}

#[tokio::test]
async fn export_leaf_refuses_a_grid() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": "g", "name": "Tasks", "layout": 1, "children": []}
            ])));
        })
        .await;
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(&server).await;
    let err = cmd_export(
        &ctx,
        "ws",
        Some("Tasks"),
        dir.path().join("t.md").to_str().unwrap(),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("grid"), "{err}");
}

#[tokio::test]
async fn import_refuses_the_workspace_root() {
    let server = MockServer::start_async().await;
    let any = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    let ctx = ctx(&server).await;
    let err = cmd_import(&ctx, "ws", "/", ".", false, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("appf ls"), "{err}");
    assert_eq!(any.calls_async().await, 0);
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[tokio::test]
async fn a_title_for_a_folder_is_refused_before_any_request() {
    let server = MockServer::start_async().await;
    let any = server
        .mock_async(|_when, then| {
            then.status(500);
        })
        .await;
    let ctx = ctx(&server).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.md"), "text").unwrap();
    let error = cmd_import(
        &ctx,
        "ws",
        PARENT,
        dir.path().to_str().unwrap(),
        false,
        Some("Name"),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("--title is for a single Markdown file"),
        "{error}"
    );
    any.assert_calls_async(0).await;
}

#[tokio::test]
async fn import_directory_creates_pages_and_uploads_images() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("notes");
    write(&root.join("README.md"), "Intro text for the folder.\n");
    write(&root.join("alpha.md"), "# Alpha\n\n![pic](img/dot.png)\n\n![remote](https://example.com/x.png)\n\n![gone](missing.png)\n");
    write(&root.join("sub/beta.md"), "Beta **bold** text.\n");
    std::fs::create_dir_all(root.join("img")).unwrap();
    std::fs::write(root.join("img/dot.png"), [0x89, b'P', b'N', b'G']).unwrap();

    let server = MockServer::start_async().await;
    let folder_page = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/workspace/ws/page-view")
                .body_includes("\"name\":\"notes\"")
                .body_includes(format!("\"parent_view_id\":\"{PARENT}\""))
                .body_includes("Intro text for the folder.");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let alpha = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/workspace/ws/page-view")
                .body_includes("\"name\":\"alpha\"")
                .body_includes("/api/file_storage/ws/v1/blob/")
                .body_includes("https://example.com/x.png");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let other_pages = server
        .mock_async(|when, then| {
            when.method(POST).path("/api/workspace/ws/page-view");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let upload = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path_includes("/api/file_storage/ws/v1/blob/")
                .header("content-type", "image/png");
            then.status(200).json_body(ok(json!({"file_id": "f1.png"})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([])));
        })
        .await;

    let ctx = ctx(&server).await;
    let summary = cmd_import(&ctx, "ws", PARENT, root.to_str().unwrap(), false, None)
        .await
        .unwrap();

    folder_page.assert_async().await;
    alpha.assert_async().await;
    upload.assert_async().await;
    assert_eq!(other_pages.calls_async().await, 2);
    assert_eq!(summary.created_page_count, 4, "{:?}", summary.errors);
    assert_eq!(summary.uploaded_asset_count, 1);
    assert_eq!(summary.error_count, 0, "{:?}", summary.errors);
    let warnings = warnings_about_the_files(&summary);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("missing.png"), "{warnings:?}");
    let titles: Vec<&str> = summary
        .created_pages
        .iter()
        .map(|p| p.title.as_str())
        .collect();
    assert_eq!(titles, ["notes", "alpha", "sub", "beta"]);
    assert!(!titles.contains(&"README"));
}

#[tokio::test]
async fn import_file_with_no_assets_and_a_title() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.md");
    write(&file, "Text ![pic](dot.png)\n");
    std::fs::write(dir.path().join("dot.png"), [1, 2, 3]).unwrap();

    let server = MockServer::start_async().await;
    let page = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/workspace/ws/page-view")
                .body_includes("\"name\":\"My title\"")
                .body_includes("dot.png");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let upload = server
        .mock_async(|when, then| {
            when.method(PUT).path_includes("/api/file_storage/");
            then.status(200).json_body(ok(json!({"file_id": "f"})));
        })
        .await;
    let ctx = ctx(&server).await;
    let summary = cmd_import(
        &ctx,
        "ws",
        PARENT,
        file.to_str().unwrap(),
        true,
        Some("My title"),
    )
    .await
    .unwrap();
    page.assert_async().await;
    assert_eq!(upload.calls_async().await, 0);
    assert_eq!(summary.created_page_count, 1);
    assert_eq!(summary.uploaded_asset_count, 0);
}

#[tokio::test]
async fn a_text_file_is_read_as_markdown_and_named_after_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Shopping.TXT");
    write(&file, "# Week\n\n- milk\n");
    let server = MockServer::start_async().await;
    let page = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/workspace/ws/page-view")
                .body_includes("\"name\":\"Shopping\"")
                .body_includes("\"type\":\"heading\"")
                .body_includes("\"type\":\"bulleted_list\"");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let ctx = ctx(&server).await;
    let summary = cmd_import(&ctx, "ws", PARENT, file.to_str().unwrap(), false, None)
        .await
        .unwrap();
    page.assert_async().await;
    assert_eq!(summary.created_page_count, 1);
    let other = dir.path().join("notes.rtf");
    write(&other, "text");
    let refused = cmd_import(&ctx, "ws", PARENT, other.to_str().unwrap(), false, None)
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("Markdown or text"),
        "{refused}"
    );
}

#[tokio::test]
async fn import_keeps_the_link_of_an_image_that_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.md");
    write(&file, "Before\n\n![gone](missing.png)\n\nAfter\n");

    let server = MockServer::start_async().await;
    let page = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/workspace/ws/page-view")
                .body_includes("Before")
                .body_includes("missing.png")
                .body_includes("After");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let upload = server
        .mock_async(|when, then| {
            when.method(PUT).path_includes("/api/file_storage/");
            then.status(200).json_body(ok(json!({"file_id": "f"})));
        })
        .await;
    let ctx = ctx(&server).await;
    let summary = cmd_import(&ctx, "ws", PARENT, file.to_str().unwrap(), false, None)
        .await
        .unwrap();
    page.assert_async().await;
    assert_eq!(upload.calls_async().await, 0);
    assert_eq!(summary.created_page_count, 1, "{:?}", summary.errors);
    assert_eq!(summary.uploaded_asset_count, 0);
    let warnings = warnings_about_the_files(&summary);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("missing.png"), "{warnings:?}");
}

#[tokio::test]
async fn import_looks_up_mentions_and_keeps_the_ones_it_cannot_find_as_plain_text() {
    const PLAN: &str = "a1111111-1111-4111-8111-111111111111";
    const ADA: &str = "b2222222-2222-4222-8222-222222222222";
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.md");
    write(
        &file,
        "See @[Plan](General/Plan), @[Gone](General/Gone), @[Ada](person:ada@example.com) and @[Bob](person:bob@example.com).\n",
    );

    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([{
                "view_id": "c3333333-3333-4333-8333-333333333333", "name": "General",
                "children": [{"view_id": PLAN, "name": "Plan", "children": []}],
            }])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/workspace/ws/mentionable-person");
            then.status(200).json_body(ok(json!({"persons": [
                {"person_id": ADA, "name": "Ada", "email": "ada@example.com"},
            ]})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/user/profile");
            then.status(200).json_body(ok(json!({"uuid": ADA})));
        })
        .await;
    let page = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/workspace/ws/page-view")
                .body_includes(format!("\"page_id\":\"{PLAN}\""))
                .body_includes(format!("\"person_id\":\"{ADA}\""))
                .body_includes("\"insert\":\"@General/Gone\"")
                .body_includes("\"insert\":\"@Bob\"");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let ctx = ctx(&server).await;
    let summary = cmd_import(&ctx, "ws", PARENT, file.to_str().unwrap(), true, None)
        .await
        .unwrap();
    page.assert_async().await;
    assert_eq!(summary.created_page_count, 1, "{:?}", summary.errors);
    let warnings = warnings_about_the_files(&summary);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings[0].starts_with("Mention kept as plain text in ")
            && warnings[0].contains("@General/Gone"),
        "{warnings:?}"
    );
    assert!(warnings[1].contains("@Bob"), "{warnings:?}");
}

#[tokio::test]
async fn import_keeps_a_mention_of_an_unknown_id_as_text_with_a_warning() {
    const PLAN: &str = "a1111111-1111-4111-8111-111111111111";
    const GONE: &str = "a9999999-9999-4999-8999-999999999999";
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.md");
    write(
        &file,
        &format!("See @[Plan]({PLAN}) and @[Gone]({GONE}).\n"),
    );

    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": PLAN, "name": "Plan", "children": []},
            ])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/ws/view/{GONE}"))
                .query_param("depth", "0");
            then.status(404)
                .json_body(json!({"code": -2, "message": "view not found"}));
        })
        .await;
    let page = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/workspace/ws/page-view")
                .body_includes(format!("\"page_id\":\"{PLAN}\""))
                .body_includes(format!("\"insert\":\"@{GONE}\""));
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let ctx = ctx(&server).await;
    let summary = cmd_import(&ctx, "ws", PARENT, file.to_str().unwrap(), true, None)
        .await
        .unwrap();
    page.assert_async().await;
    assert_eq!(summary.created_page_count, 1, "{:?}", summary.errors);
    let warnings = warnings_about_the_files(&summary);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("Mention kept as plain text in ")
            && warnings[0].contains(&format!("@{GONE}"))
            && warnings[0].contains("There is no page"),
        "{warnings:?}"
    );
}

#[derive(Clone, Default)]
struct FakeFolder {
    children: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<String>>>>,
    names: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
}

impl FakeFolder {
    fn answer(&self, request: &httpmock::HttpMockRequest) -> httpmock::HttpMockResponse {
        let path = request.uri().path().to_string();
        let mut children = self.children.lock().unwrap();
        let data = if request.method_str() == "GET" && path.ends_with("/folder") {
            let parent = request.query_params_map()["root_view_id"].clone();
            let kids: Vec<Value> = children
                .get(&parent)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|id| json!({"view_id": id, "children": []}))
                .collect();
            json!({"view_id": parent, "children": kids})
        } else if path.ends_with("/move") {
            let body: Value = serde_json::from_slice(request.body_ref()).unwrap();
            let id = path.split('/').rev().nth(1).unwrap().to_string();
            let parent = body["new_parent_view_id"].as_str().unwrap().to_string();
            let list = children.entry(parent).or_default();
            list.retain(|x| *x != id);
            let at = match body["prev_view_id"].as_str() {
                Some(prev) => list.iter().position(|x| x == prev).unwrap() + 1,
                None => 0,
            };
            list.insert(at, id);
            json!(null)
        } else {
            let body: Value = serde_json::from_slice(request.body_ref()).unwrap();
            let id = body["view_id"].as_str().unwrap().to_string();
            let parent = body["parent_view_id"].as_str().unwrap().to_string();
            self.names
                .lock()
                .unwrap()
                .insert(id.clone(), body["name"].as_str().unwrap().to_string());
            children.entry(parent).or_default().insert(0, id.clone());
            json!({"view_id": id})
        };
        httpmock::HttpMockResponse::builder()
            .status(200)
            .header("content-type", "application/json")
            .body(ok(data).to_string())
            .build()
    }

    fn tree(&self, parent: &str, depth: usize, out: &mut Vec<String>) {
        let kids = self
            .children
            .lock()
            .unwrap()
            .get(parent)
            .cloned()
            .unwrap_or_default();
        for id in kids {
            let name = self.names.lock().unwrap()[&id].clone();
            out.push(format!("{}{name}", "  ".repeat(depth)));
            self.tree(&id, depth + 1, out);
        }
    }
}

#[tokio::test]
async fn import_of_a_folder_keeps_the_files_in_name_order_and_the_folders_after_them() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tree");
    for file in ["a", "b", "c"] {
        write(&root.join(format!("{file}.md")), "# Text\n\nOne line.\n");
    }
    for folder in ["sub-a", "sub-b", "sub-c"] {
        for file in ["x", "y", "z"] {
            write(
                &root.join(folder).join(format!("{file}.md")),
                "# Text\n\nOne line.\n",
            );
        }
    }

    let server = MockServer::start_async().await;
    let fake = FakeFolder::default();
    let responder = fake.clone();
    server
        .mock_async(move |when, then| {
            when.path_includes("/api/workspace/ws/");
            then.respond_with(move |request| responder.answer(request));
        })
        .await;

    let ctx = ctx(&server).await;
    let summary = cmd_import(&ctx, "ws", PARENT, root.to_str().unwrap(), false, None)
        .await
        .unwrap();
    assert_eq!(summary.error_count, 0, "{:?}", summary.errors);

    let mut tree = Vec::new();
    fake.tree(PARENT, 0, &mut tree);
    let expected = [
        "tree", "  a", "  b", "  c", "  sub-a", "    x", "    y", "    z", "  sub-b", "    x",
        "    y", "    z", "  sub-c", "    x", "    y", "    z",
    ];
    assert_eq!(tree, expected);
}
