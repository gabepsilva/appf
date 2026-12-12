use std::path::{Path, PathBuf};

use appf_core::{AppFlowyClient, Ctx};
use appf_sync::export::{fetch_collab_markdown, fetch_page_markdown, write_in_place_of};
use appf_sync::importer::{ImportSummary, MarkdownImporter};
use appf_sync::{cmd_export, cmd_import, file_inside_directory, leaf_file_path};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{Array, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

const PARENT: &str = "11111111-2222-3333-4444-555555555555";
const PAGE: &str = "00000000-0000-4000-8000-000000000001";
const SECRET_MARKER: &str = "MADE-UP-SECRET";

async fn ctx(server: &MockServer) -> Ctx {
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("token".into())).await;
    Ctx::for_test(client, true, Some("ws".into()))
}

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "", "data": data})
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

struct Sandbox {
    _dir: tempfile::TempDir,
    home: PathBuf,
    folder: PathBuf,
}

fn sandbox() -> Sandbox {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let folder = home.join("Downloads/untrusted");
    std::fs::create_dir_all(&folder).unwrap();
    Sandbox {
        _dir: dir,
        home,
        folder,
    }
}

struct ImportRun {
    result: appf_core::Result<ImportSummary>,
    uploads: usize,
    pages: usize,
    requests_with_secret: usize,
}

impl ImportRun {
    fn summary(&self) -> &ImportSummary {
        self.result.as_ref().expect("import succeeds")
    }
}

async fn import(local: &Path) -> ImportRun {
    let server = MockServer::start_async().await;
    let with_secret = server
        .mock_async(|when, then| {
            when.body_includes(SECRET_MARKER);
            then.status(200).json_body(ok(json!({"file_id": "f1", "view_id": "x"})));
        })
        .await;
    let upload = server
        .mock_async(|when, then| {
            when.method(PUT).path_includes("/api/file_storage/ws/v1/blob/");
            then.status(200).json_body(ok(json!({"file_id": "f1"})));
        })
        .await;
    let page = server
        .mock_async(|when, then| {
            when.method(POST).path("/api/workspace/ws/page-view");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;

    let ctx = ctx(&server).await;
    let result = cmd_import(&ctx, "ws", PARENT, local.to_str().unwrap(), false, None).await;
    ImportRun {
        result,
        uploads: upload.calls_async().await,
        pages: page.calls_async().await,
        requests_with_secret: with_secret.calls_async().await,
    }
}

fn titles(summary: &ImportSummary) -> Vec<&str> {
    summary
        .created_pages
        .iter()
        .map(|page| page.title.as_str())
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn import_skips_a_markdown_file_that_is_a_second_name_of_a_file_outside_the_folder() {
    let sandbox = sandbox();
    write(&sandbox.home.join("diary.txt"), "MADE-UP-SECRET-HARDLINK");
    write(&sandbox.folder.join("real.md"), "Plain text.\n");
    std::fs::hard_link(sandbox.home.join("diary.txt"), sandbox.folder.join("zz.md")).unwrap();

    let run = import(&sandbox.folder).await;

    assert_eq!(run.requests_with_secret, 0, "a private file left the machine");
    let summary = run.summary();
    assert_eq!(titles(summary), ["untrusted", "real"]);
    assert_eq!(summary.warning_count, 1, "{:?}", summary.warnings);
    assert!(summary.warnings[0].contains("Skipped Markdown file"), "{:?}", summary.warnings);
    assert!(summary.warnings[0].contains("more than one hard link"), "{:?}", summary.warnings);
    assert!(summary.warnings[0].contains("zz.md"), "{:?}", summary.warnings);
}

#[cfg(unix)]
#[tokio::test]
async fn import_does_not_read_an_index_file_that_is_a_second_name_of_a_file_outside_the_folder() {
    let sandbox = sandbox();
    write(&sandbox.home.join("diary.txt"), "MADE-UP-SECRET-INDEX");
    write(&sandbox.folder.join("real.md"), "Plain text.\n");
    std::fs::hard_link(sandbox.home.join("diary.txt"), sandbox.folder.join("README.md")).unwrap();

    let run = import(&sandbox.folder).await;

    assert_eq!(run.requests_with_secret, 0, "a private file left the machine");
    let summary = run.summary();
    assert_eq!(titles(summary), ["untrusted", "real"]);
    assert!(
        summary.warnings.iter().any(|w| w.contains("more than one hard link") && w.contains("README.md")),
        "{:?}",
        summary.warnings
    );
}

#[cfg(unix)]
#[tokio::test]
async fn import_refuses_a_single_markdown_file_that_has_a_second_name() {
    let sandbox = sandbox();
    write(&sandbox.home.join("diary.md"), "MADE-UP-SECRET-FILE");
    let second_name = sandbox.folder.join("notes.md");
    std::fs::hard_link(sandbox.home.join("diary.md"), &second_name).unwrap();

    let run = import(&second_name).await;

    let error = run.result.as_ref().unwrap_err().to_string();
    assert!(error.contains("more than one hard link"), "{error}");
    assert!(error.contains("was not imported"), "{error}");
    assert_eq!(run.requests_with_secret + run.uploads + run.pages, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn import_does_not_upload_an_image_that_is_a_second_name_of_a_file_outside_the_folder() {
    let sandbox = sandbox();
    write(&sandbox.home.join("notes.txt"), "MADE-UP-SECRET-IMAGE");
    write(&sandbox.folder.join("page.md"), "# Hi\n\n![c](pic.png)\n");
    std::fs::hard_link(sandbox.home.join("notes.txt"), sandbox.folder.join("pic.png")).unwrap();

    let run = import(&sandbox.folder).await;

    assert_eq!(run.requests_with_secret, 0, "a private file left the machine");
    assert_eq!(run.uploads, 0);
    let summary = run.summary();
    assert_eq!(summary.uploaded_asset_count, 0);
    assert_eq!(titles(summary), ["untrusted", "page"]);
    assert!(
        summary
            .errors
            .iter()
            .any(|e| e.path.ends_with("pic.png") && e.error.contains("more than one hard link")),
        "{:?}",
        summary.errors
    );
}

#[tokio::test]
async fn import_still_reads_plain_files_and_uploads_plain_images() {
    let sandbox = sandbox();
    write(&sandbox.folder.join("page.md"), "Text of the page.\n\n![c](img/a.png)\n");
    write(&sandbox.folder.join("img/a.png"), "made-up image bytes");

    let run = import(&sandbox.folder).await;

    let summary = run.summary();
    assert_eq!(titles(summary), ["untrusted", "page"]);
    assert_eq!(run.uploads, 1);
    assert_eq!(summary.uploaded_asset_count, 1);
    assert_eq!(summary.warning_count, 0, "{:?}", summary.warnings);
    assert_eq!(summary.error_count, 0, "{:?}", summary.errors);
    assert_eq!(summary.created_pages[1].block_count, 2, "{:?}", summary.created_pages[1]);
}

#[tokio::test]
async fn import_sends_no_request_when_the_workspace_id_is_two_dots() {
    let sandbox = sandbox();
    write(&sandbox.folder.join("page.md"), "Text.\n");
    let server = MockServer::start_async().await;
    let requests = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("token".into())).await;
    let mut importer = MarkdownImporter::new(client, "..");

    let summary = importer
        .import_directory(sandbox.folder.to_str().unwrap(), PARENT, true)
        .await
        .unwrap();

    assert_eq!(requests.calls_async().await, 0);
    assert!(summary.created_pages.is_empty());
    assert!(summary.error_count >= 1, "{:?}", summary.errors);
}

#[tokio::test]
async fn import_keeps_a_workspace_id_with_slashes_inside_one_part_of_the_request_path() {
    let sandbox = sandbox();
    write(&sandbox.folder.join("page.md"), "Text.\n");
    let server = MockServer::start_async().await;
    let encoded = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/workspace/a%2F..%2Fb%3Fc%23d/page-view");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let other = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("token".into())).await;
    let mut importer = MarkdownImporter::new(client, "a/../b?c#d");

    importer
        .import_directory(sandbox.folder.to_str().unwrap(), PARENT, true)
        .await
        .unwrap();

    assert_eq!(encoded.calls_async().await, 2);
    assert_eq!(other.calls_async().await, 0);
}

#[tokio::test]
async fn page_and_collab_fetches_send_no_request_when_the_workspace_id_is_dots() {
    let server = MockServer::start_async().await;
    let requests = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("token".into())).await;

    for hostile in ["..", ".", ""] {
        let error = fetch_page_markdown(&client, hostile, PAGE, Some("T"), 2, 0.0).await;
        assert!(error.is_err(), "{hostile:?}");
        let (markdown, attempts) = fetch_collab_markdown(&client, hostile, PAGE, Some("T")).await;
        assert!(markdown.is_none(), "{hostile:?}");
        assert!(attempts[0].contains("not sent"), "{hostile:?}: {attempts:?}");
    }
    assert_eq!(requests.calls_async().await, 0);
}

#[test]
fn a_file_name_that_would_leave_the_export_directory_is_refused() {
    let directory = Path::new("/made-up/export");

    for name in ["../x.md", "a/b.md", "..", ".", "", "/abs.md", "a/../../x.md"] {
        let error = file_inside_directory(directory, name).unwrap_err().to_string();
        assert!(error.contains("would leave the export directory"), "{name}: {error}");
    }
    assert_eq!(
        file_inside_directory(directory, "Page.md").unwrap(),
        directory.join("Page.md")
    );
    assert_eq!(
        file_inside_directory(directory, "..Page..md").unwrap(),
        directory.join("..Page..md")
    );
}

#[test]
fn a_page_exported_into_a_directory_stays_in_it_whatever_the_server_names_the_page() {
    let dir = tempfile::tempdir().unwrap();

    for name in ["../../evil", "..", ".", "a/b", "/etc/made-up", "..\\..\\evil", "", "x/../../y"] {
        let file = leaf_file_path(dir.path().to_path_buf(), name).unwrap();
        assert_eq!(file.parent(), Some(dir.path()), "{name}: {}", file.display());
        assert_eq!(file.extension().and_then(|e| e.to_str()), Some("md"), "{name}");
    }
}

fn paragraph_update(text: &str) -> Vec<u8> {
    let doc = Doc::new();
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = data.insert(&mut txn, "document", MapPrelim::default());
    document.insert(&mut txn, "page_id", "root");
    let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
    let root = blocks.insert(&mut txn, "root", MapPrelim::default());
    root.insert(&mut txn, "ty", "page");
    root.insert(&mut txn, "data", "{}");
    root.insert(&mut txn, "children", "c_root");
    let paragraph = blocks.insert(&mut txn, "b0", MapPrelim::default());
    paragraph.insert(&mut txn, "ty", "paragraph");
    paragraph.insert(&mut txn, "data", "{}");
    paragraph.insert(&mut txn, "children", "c_b0");
    paragraph.insert(&mut txn, "external_id", "t_b0");
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let root_children = children.insert(&mut txn, "c_root", ArrayPrelim::default());
    root_children.push_back(&mut txn, "b0");
    children.insert(&mut txn, "c_b0", ArrayPrelim::default());
    let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
    text_map.insert(&mut txn, "t_b0", TextPrelim::new(text));
    drop(txn);
    let update = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    update
}

async fn server_with_one_page(name: &str) -> MockServer {
    let server = MockServer::start_async().await;
    let tree = ok(json!({"view_id": "ws", "name": "", "children": [
        {"view_id": "space", "name": "General", "is_space": true, "layout": 0, "children": [
            {"view_id": PAGE, "name": name, "layout": 0, "children": []}
        ]}
    ]}));
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(tree);
        })
        .await;
    let bytes: Vec<u64> = paragraph_update("body text")
        .iter()
        .map(|b| u64::from(*b))
        .collect();
    server
        .mock_async(|when, then| {
            when.method(GET).path_includes("/page-view/");
            then.status(200)
                .json_body(ok(json!({"data": {"encoded_collab": bytes}})));
        })
        .await;
    server
}

#[tokio::test]
async fn export_of_one_page_writes_the_file_and_takes_a_new_name_when_it_exists() {
    let server = server_with_one_page("Note").await;
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(&server).await;
    let out = dir.path().to_str().unwrap();

    let first = cmd_export(&ctx, "ws", Some("General/Note"), out).await.unwrap();
    let second = cmd_export(&ctx, "ws", Some("General/Note"), out).await.unwrap();

    assert_eq!(first.path, dir.path().join("Note.md"));
    assert_ne!(second.path, first.path);
    assert_eq!(second.path.parent(), Some(dir.path()));
    for file in [&first.path, &second.path] {
        assert!(std::fs::read_to_string(file).unwrap().contains("body text"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn export_of_one_page_does_not_write_through_a_link_that_points_outside() {
    let server = server_with_one_page("Note").await;
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside/profile.md");
    std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
    let export = dir.path().join("export");
    std::fs::create_dir_all(&export).unwrap();
    std::os::unix::fs::symlink(&outside, export.join("Note.md")).unwrap();
    let ctx = ctx(&server).await;

    let result = cmd_export(&ctx, "ws", Some("General/Note"), export.to_str().unwrap()).await;

    assert!(!outside.exists(), "the export wrote through the link");
    let error = result.unwrap_err().to_string();
    assert!(error.contains("does not write over a file or through a link"), "{error}");
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_page_file_of_a_folder_export_takes_the_place_of_the_file_that_was_there() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Page.md");
    std::fs::write(&file, "earlier text").unwrap();

    write_in_place_of(&file, "new text").unwrap();

    assert_eq!(std::fs::read_to_string(&file).unwrap(), "new text");
    assert_eq!(names_in(dir.path()), ["Page.md"]);
}

#[cfg(unix)]
#[test]
fn a_page_file_of_a_folder_export_takes_the_place_of_a_link_and_leaves_its_target_alone() {
    let dir = tempfile::tempdir().unwrap();
    let export = dir.path().join("export");
    std::fs::create_dir_all(&export).unwrap();
    let kept = dir.path().join("kept.txt");
    let never = dir.path().join("never.txt");
    std::fs::write(&kept, "private text").unwrap();
    std::os::unix::fs::symlink(&kept, export.join("Page.md")).unwrap();
    std::os::unix::fs::symlink(&never, export.join("Other.md")).unwrap();

    write_in_place_of(&export.join("Page.md"), "page text").unwrap();
    write_in_place_of(&export.join("Other.md"), "other text").unwrap();

    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "private text");
    assert!(!never.exists());
    for (name, text) in [("Page.md", "page text"), ("Other.md", "other text")] {
        let file = export.join(name);
        assert!(!file.symlink_metadata().unwrap().file_type().is_symlink(), "{name}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }
    assert_eq!(names_in(&export), ["Other.md", "Page.md"]);
}

#[test]
fn a_page_file_that_cannot_be_put_in_place_leaves_no_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let taken = dir.path().join("Page.md");
    std::fs::create_dir_all(taken.join("inner")).unwrap();

    assert!(write_in_place_of(&taken, "text").is_err());

    assert_eq!(names_in(dir.path()), ["Page.md"]);
}
