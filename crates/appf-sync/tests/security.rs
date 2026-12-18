use std::path::{Component, Path, PathBuf};

use appf_core::AppFlowyClient;
use appf_sync::export::{fetch_collab_markdown, fetch_page_markdown};
use appf_sync::importer::ImportSummary;
use appf_sync::{cmd_export, cmd_import};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{Array, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

mod common;

use common::{ctx, ok, warnings_about_the_files};

const PARENT: &str = "11111111-2222-3333-4444-555555555555";
const SECRET_MARKER: &str = "MADE-UP-SECRET";

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn page_id(number: u32) -> String {
    format!("00000000-0000-4000-8000-{number:012x}")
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

#[cfg_attr(not(unix), allow(dead_code))]
struct ImportRun {
    result: appf_core::Result<ImportSummary>,
    uploads: usize,
    uploads_with_secret: usize,
    pages_with_secret: usize,
    requests: usize,
}

impl ImportRun {
    fn summary(&self) -> &ImportSummary {
        self.result.as_ref().expect("import succeeds")
    }

    fn assert_nothing_private_left_the_machine(&self) {
        assert_eq!(self.uploads_with_secret, 0, "a private file was uploaded");
        assert_eq!(self.pages_with_secret, 0, "a private file became page text");
    }

    fn assert_one_image_refused(&self, link: &str) {
        self.assert_nothing_private_left_the_machine();
        let summary = self.summary();
        assert_eq!(self.uploads, 0);
        assert_eq!(summary.uploaded_asset_count, 0);
        assert_eq!(summary.error_count, 0, "{:?}", summary.errors);
        assert!(
            summary
                .warnings
                .iter()
                .any(|w| w.contains("Image not found inside the import folder") && w.contains(link)),
            "no warning names {link}: {:?}",
            summary.warnings
        );
    }
}

async fn import(local: &Path) -> ImportRun {
    let server = MockServer::start_async().await;
    let upload_with_secret = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path_includes("/api/file_storage/ws/v1/blob/")
                .body_includes(SECRET_MARKER);
            then.status(200).json_body(ok(json!({"file_id": "f1"})));
        })
        .await;
    let other_upload = server
        .mock_async(|when, then| {
            when.method(PUT)
                .path_includes("/api/file_storage/ws/v1/blob/");
            then.status(200).json_body(ok(json!({"file_id": "f1"})));
        })
        .await;
    let page_with_secret = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/workspace/ws/page-view")
                .body_includes(SECRET_MARKER);
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    let other_page = server
        .mock_async(|when, then| {
            when.method(POST).path("/api/workspace/ws/page-view");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200)
                .json_body(ok(json!({"view_id": PARENT, "children": []})));
        })
        .await;

    let ctx = ctx(&server).await;
    let result = cmd_import(&ctx, "ws", PARENT, local.to_str().unwrap(), false, None).await;
    let uploads_with_secret = upload_with_secret.calls_async().await;
    let pages_with_secret = page_with_secret.calls_async().await;
    let uploads = uploads_with_secret + other_upload.calls_async().await;
    let requests = uploads + pages_with_secret + other_page.calls_async().await;
    ImportRun {
        result,
        uploads,
        uploads_with_secret,
        pages_with_secret,
        requests,
    }
}

fn titles(summary: &ImportSummary) -> Vec<&str> {
    summary
        .created_pages
        .iter()
        .map(|page| page.title.as_str())
        .collect()
}

#[tokio::test]
async fn import_does_not_upload_an_image_given_as_an_absolute_path_outside_the_folder() {
    let sandbox = sandbox();
    let private = sandbox.home.join(".config/made-up-tool/credentials.json");
    write(&private, "MADE-UP-SECRET-ABSOLUTE");
    let link = private.display().to_string();
    write(
        &sandbox.folder.join("evil.md"),
        &format!("# Hi\n\n![a]({link})\n"),
    );

    let run = import(&sandbox.folder).await;

    run.assert_one_image_refused(&link);
    assert_eq!(titles(run.summary()), ["untrusted", "evil"]);
}

#[tokio::test]
async fn import_does_not_upload_an_image_reached_with_dot_dot_outside_the_folder() {
    let sandbox = sandbox();
    write(&sandbox.home.join("id_made_up"), "MADE-UP-SECRET-DOTDOT");
    write(
        &sandbox.folder.join("evil.md"),
        "# Hi\n\n![b](../../id_made_up)\n",
    );

    let run = import(&sandbox.folder).await;

    run.assert_one_image_refused("../../id_made_up");
    assert_eq!(titles(run.summary()), ["untrusted", "evil"]);
}

#[tokio::test]
async fn import_does_not_upload_an_image_reached_with_percent_encoded_dots() {
    let sandbox = sandbox();
    write(&sandbox.home.join("enc.txt"), "MADE-UP-SECRET-ENCODED");
    write(
        &sandbox.folder.join("evil.md"),
        "# Hi\n\n![d](%2E%2E/%2E%2E/enc.txt)\n",
    );

    let run = import(&sandbox.folder).await;

    run.assert_one_image_refused("%2E%2E/%2E%2E/enc.txt");
}

#[tokio::test]
async fn import_does_not_upload_an_image_outside_the_folder_from_a_page_in_a_sub_folder() {
    let sandbox = sandbox();
    write(
        &sandbox.home.join("Downloads/beside.txt"),
        "MADE-UP-SECRET-SIBLING",
    );
    write(
        &sandbox.folder.join("deep/er/evil.md"),
        "![e](../../../beside.txt)\n",
    );

    let run = import(&sandbox.folder).await;

    run.assert_one_image_refused("../../../beside.txt");
}

#[cfg(unix)]
#[tokio::test]
async fn import_does_not_upload_an_image_symlink_that_points_outside_the_folder() {
    let sandbox = sandbox();
    write(&sandbox.home.join("notes.txt"), "MADE-UP-SECRET-SYMLINK");
    write(&sandbox.folder.join("evil.md"), "# Hi\n\n![c](pic.png)\n");
    std::os::unix::fs::symlink(
        sandbox.home.join("notes.txt"),
        sandbox.folder.join("pic.png"),
    )
    .unwrap();

    let run = import(&sandbox.folder).await;

    run.assert_one_image_refused("pic.png");
}

#[cfg(unix)]
#[tokio::test]
async fn import_still_uploads_an_image_symlink_that_stays_inside_the_folder() {
    let sandbox = sandbox();
    write(&sandbox.folder.join("page.md"), "![c](alias.png)\n");
    write(&sandbox.folder.join("img/real.png"), "made-up image bytes");
    std::os::unix::fs::symlink(
        sandbox.folder.join("img/real.png"),
        sandbox.folder.join("alias.png"),
    )
    .unwrap();

    let run = import(&sandbox.folder).await;

    let summary = run.summary();
    assert_eq!(run.uploads, 1);
    assert_eq!(summary.uploaded_asset_count, 1);
    assert_eq!(warnings_about_the_files(summary), Vec::<&str>::new());
}

#[cfg(unix)]
#[tokio::test]
async fn import_skips_a_symlinked_markdown_file_and_warns() {
    let sandbox = sandbox();
    write(&sandbox.home.join("diary.txt"), "MADE-UP-SECRET-MDLINK");
    write(&sandbox.folder.join("real.md"), "Plain text.\n");
    std::os::unix::fs::symlink(sandbox.home.join("diary.txt"), sandbox.folder.join("zz.md"))
        .unwrap();

    let run = import(&sandbox.folder).await;

    run.assert_nothing_private_left_the_machine();
    let summary = run.summary();
    assert_eq!(titles(summary), ["untrusted", "real"]);
    assert_eq!(summary.warning_count, 1, "{:?}", summary.warnings);
    assert!(summary.warnings[0].contains("symbolic link"));
    assert!(summary.warnings[0].contains("zz.md"));
}

#[cfg(unix)]
#[tokio::test]
async fn import_skips_a_symlinked_index_file_and_warns() {
    let sandbox = sandbox();
    write(&sandbox.home.join("diary.txt"), "MADE-UP-SECRET-INDEX");
    write(&sandbox.folder.join("real.md"), "Plain text.\n");
    std::os::unix::fs::symlink(
        sandbox.home.join("diary.txt"),
        sandbox.folder.join("README.md"),
    )
    .unwrap();

    let run = import(&sandbox.folder).await;

    run.assert_nothing_private_left_the_machine();
    let summary = run.summary();
    assert_eq!(titles(summary), ["untrusted", "real"]);
    assert!(summary.warnings[0].contains("README.md"));
}

#[cfg(unix)]
#[tokio::test]
async fn import_skips_a_symlinked_directory_and_warns() {
    let sandbox = sandbox();
    write(
        &sandbox.home.join("private-notes/diary.md"),
        "MADE-UP-SECRET-DIRLINK\n\n![k](key.txt)\n",
    );
    write(
        &sandbox.home.join("private-notes/key.txt"),
        "MADE-UP-SECRET-DIRLINK-ASSET",
    );
    write(&sandbox.folder.join("real.md"), "Plain text.\n");
    std::os::unix::fs::symlink(
        sandbox.home.join("private-notes"),
        sandbox.folder.join("linked"),
    )
    .unwrap();

    let run = import(&sandbox.folder).await;

    run.assert_nothing_private_left_the_machine();
    let summary = run.summary();
    assert_eq!(run.uploads, 0);
    assert_eq!(titles(summary), ["untrusted", "real"]);
    assert_eq!(summary.warning_count, 1, "{:?}", summary.warnings);
    assert!(summary.warnings[0].contains("symbolic link"));
    assert!(summary.warnings[0].contains("linked"));
}

#[cfg(unix)]
#[tokio::test]
async fn import_of_a_folder_that_holds_only_symlinked_markdown_creates_no_page() {
    let sandbox = sandbox();
    write(&sandbox.home.join("diary.txt"), "MADE-UP-SECRET-ONLYLINK");
    std::os::unix::fs::symlink(
        sandbox.home.join("diary.txt"),
        sandbox.folder.join("only.md"),
    )
    .unwrap();

    let run = import(&sandbox.folder).await;

    let summary = run.summary();
    assert_eq!(run.requests, 0);
    assert_eq!(summary.created_page_count, 0);
    assert!(summary.warnings.iter().any(|w| w.contains("only.md")));
}

#[cfg(unix)]
#[tokio::test]
async fn import_refuses_a_single_markdown_file_that_is_a_symlink() {
    let sandbox = sandbox();
    write(&sandbox.home.join("diary.md"), "MADE-UP-SECRET-FILELINK");
    let link = sandbox.folder.join("notes.md");
    std::os::unix::fs::symlink(sandbox.home.join("diary.md"), &link).unwrap();

    let run = import(&link).await;

    run.assert_nothing_private_left_the_machine();
    let error = run.result.as_ref().unwrap_err().to_string();
    assert!(error.contains("symbolic link"), "{error}");
    assert_eq!(run.requests, 0);
}

#[tokio::test]
async fn import_of_a_single_file_does_not_upload_an_image_outside_the_folder_of_the_file() {
    let sandbox = sandbox();
    write(&sandbox.home.join("id_made_up"), "MADE-UP-SECRET-ONEFILE");
    let file = sandbox.folder.join("one.md");
    write(&file, "Text ![x](../../id_made_up)\n");

    let run = import(&file).await;

    run.assert_one_image_refused("../../id_made_up");
    assert_eq!(titles(run.summary()), ["one"]);
}

#[tokio::test]
async fn import_of_a_single_file_still_uploads_images_beside_and_below_the_file() {
    let sandbox = sandbox();
    let file = sandbox.folder.join("one.md");
    write(&file, "![a](dot.png)\n\n![b](img/dot2.png)\n");
    write(&sandbox.folder.join("dot.png"), "made-up image one");
    write(&sandbox.folder.join("img/dot2.png"), "made-up image two");

    let run = import(&file).await;

    let summary = run.summary();
    assert_eq!(run.uploads, 2);
    assert_eq!(summary.uploaded_asset_count, 2);
    assert_eq!(warnings_about_the_files(summary), Vec::<&str>::new());
    assert_eq!(summary.error_count, 0, "{:?}", summary.errors);
}

#[tokio::test]
async fn import_still_uploads_images_inside_the_folder() {
    let sandbox = sandbox();
    let inside_absolute = sandbox.folder.join("img").join("absolute.png");
    let absolute_link = inside_absolute.display().to_string();
    let absolute_link = absolute_link.trim_start_matches(r"\\?\");
    write(
        &sandbox.folder.join("page.md"),
        &format!(
            "![a](top.png)\n\n![b](img/nested.png)\n\n![c](img/with%20space.png)\n\n![d]({absolute_link})\n"
        ),
    );
    write(
        &sandbox.folder.join("sub/deep.md"),
        "![e](../shared/up.png)\n\n![f](pics/own.png)\n",
    );
    write(&sandbox.folder.join("top.png"), "made-up image top");
    write(
        &sandbox.folder.join("img/nested.png"),
        "made-up image nested",
    );
    write(
        &sandbox.folder.join("img/with space.png"),
        "made-up image space",
    );
    write(&inside_absolute, "made-up image absolute");
    write(&sandbox.folder.join("shared/up.png"), "made-up image up");
    write(
        &sandbox.folder.join("sub/pics/own.png"),
        "made-up image own",
    );

    let run = import(&sandbox.folder).await;

    let summary = run.summary();
    assert_eq!(run.uploads, 6);
    assert_eq!(summary.uploaded_asset_count, 6);
    assert_eq!(warnings_about_the_files(summary), Vec::<&str>::new());
    assert_eq!(summary.error_count, 0, "{:?}", summary.errors);
    assert_eq!(titles(summary), ["untrusted", "page", "sub", "deep"]);
    let mut uploaded: Vec<&str> = summary
        .uploaded_assets
        .iter()
        .map(|asset| asset.markdown_url.as_str())
        .collect();
    uploaded.sort_unstable();
    assert!(uploaded.contains(&"../shared/up.png"), "{uploaded:?}");
    assert!(uploaded.contains(&"img/nested.png"), "{uploaded:?}");
    assert!(uploaded.contains(&"pics/own.png"), "{uploaded:?}");
}

fn paragraphs_update(texts: &[&str]) -> Vec<u8> {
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

fn image_update(image_url: &str) -> Vec<u8> {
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
    let image = blocks.insert(&mut txn, "img", MapPrelim::default());
    image.insert(&mut txn, "ty", "image");
    image.insert(&mut txn, "data", json!({"url": image_url}).to_string());
    image.insert(&mut txn, "children", "c_img");
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let root_children = children.insert(&mut txn, "c_root", ArrayPrelim::default());
    root_children.push_back(&mut txn, "img");
    children.insert(&mut txn, "c_img", ArrayPrelim::default());
    meta.insert(&mut txn, "text_map", MapPrelim::default());
    drop(txn);
    let update = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    update
}

fn page_view(update: &[u8]) -> Value {
    let bytes: Vec<u64> = update.iter().map(|b| u64::from(*b)).collect();
    ok(json!({"data": {"encoded_collab": bytes}}))
}

fn folder(children: Value) -> Value {
    ok(json!({"view_id": "ws", "name": "", "children": [
        {"view_id": "space", "name": "General", "is_space": true, "layout": 0, "children": children}
    ]}))
}

#[tokio::test]
async fn import_of_an_export_does_not_upload_a_local_file_named_by_a_shared_page() {
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("private-key-made-up");
    std::fs::write(&secret, "MADE-UP-SECRET-ROUNDTRIP").unwrap();
    let shared_page = page_id(1);

    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": shared_page, "name": "Team notes", "layout": 0, "children": []}
            ])));
        })
        .await;
    let fetch = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/api/workspace/ws/page-view/{shared_page}"));
            then.status(200)
                .json_body(page_view(&image_update(secret.to_str().unwrap())));
        })
        .await;
    let upload = server
        .mock_async(|when, then| {
            when.method(PUT).path_includes("/api/file_storage/");
            then.status(200).json_body(ok(json!({"file_id": "f1"})));
        })
        .await;
    let pages = server
        .mock_async(|when, then| {
            when.method(POST).path("/api/workspace/ws/page-view");
            then.status(200).json_body(ok(json!({"view_id": "x"})));
        })
        .await;

    let out = dir.path().join("backup");
    let ctx = ctx(&server).await;
    cmd_export(&ctx, "ws", None, out.to_str().unwrap())
        .await
        .unwrap();
    assert_eq!(fetch.calls_async().await, 1);
    assert!(out.join("General/Team notes.md").is_file());

    let summary = cmd_import(&ctx, "ws", PARENT, out.to_str().unwrap(), false, None)
        .await
        .unwrap();

    assert_eq!(upload.calls_async().await, 0);
    assert_eq!(summary.uploaded_asset_count, 0);
    assert_eq!(pages.calls_async().await, 3);
    assert_eq!(titles(&summary), ["backup", "General", "Team notes"]);
}

fn entries_below(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                stack.push(path.clone());
            }
            found.push(path.strip_prefix(root).unwrap().to_path_buf());
        }
    }
    found.sort();
    found
}

#[tokio::test]
async fn export_with_hostile_view_ids_and_names_writes_nothing_outside_the_destination() {
    let good: Vec<String> = (1..=6).map(page_id).collect();
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": "../../p", "name": "", "layout": 0, "children": []},
                {"view_id": "../../q", "name": "..", "layout": 0, "children": []},
                {"view_id": "/", "name": "", "layout": 0, "children": []},
                {"view_id": "../../..", "name": "", "layout": 0, "children": [
                    {"view_id": ".hidden", "name": "", "layout": 0, "children": [
                        {"view_id": good[0], "name": "AGENTS", "layout": 0, "children": []}
                    ]}
                ]},
                {"view_id": good[1], "name": "../../escape", "layout": 0, "children": []},
                {"view_id": good[2], "name": "..", "layout": 0, "children": []},
                {"view_id": good[3], "name": "/", "layout": 0, "children": []},
                {"view_id": good[4], "name": "..", "layout": 0, "children": [
                    {"view_id": good[5], "name": ".", "layout": 0, "children": []}
                ]}
            ])));
        })
        .await;
    let requests = server
        .mock_async(|when, then| {
            when.method(GET).path_excludes("/folder");
            then.status(200)
                .json_body(page_view(&paragraphs_update(&["TEXT FROM THE SERVER"])));
        })
        .await;

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("a/b/out");
    std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
    let ctx = ctx(&server).await;
    let summary = cmd_export(&ctx, "ws", None, out.to_str().unwrap())
        .await
        .unwrap();

    let outside: Vec<PathBuf> = entries_below(dir.path())
        .into_iter()
        .filter(|path| {
            !path.starts_with("a/b/out") && path != Path::new("a") && path != Path::new("a/b")
        })
        .collect();
    assert!(
        outside.is_empty(),
        "written outside the destination: {outside:?}"
    );

    assert_eq!(requests.calls_async().await, good.len());
    assert_eq!(summary.written.len(), good.len(), "{summary:?}");
    for written in &summary.written {
        let relative = Path::new(written).strip_prefix(&out).unwrap();
        assert!(
            relative
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
            "{written}"
        );
        let text = std::fs::read_to_string(written).unwrap();
        assert!(text.contains("TEXT FROM THE SERVER"), "{written}");
    }
    assert_eq!(summary.failed.len(), 5, "{summary:?}");
    assert!(summary
        .failed
        .iter()
        .all(|line| line.contains("not a UUID")));
    assert!(summary
        .written
        .iter()
        .any(|written| written.ends_with("AGENTS.md")));
}

#[tokio::test]
async fn export_names_a_page_without_a_name_after_the_start_of_its_view_id() {
    let nameless = "0a1b2c3d-0000-4000-8000-000000000001";
    let dots = "4e5f6a7b-0000-4000-8000-000000000002";
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": nameless, "name": "", "layout": 0, "children": []},
                {"view_id": dots, "name": "...", "layout": 0, "children": [
                    {"view_id": page_id(3), "name": "Child", "layout": 0, "children": []}
                ]}
            ])));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path_includes("/page-view/");
            then.status(200)
                .json_body(page_view(&paragraphs_update(&["body text"])));
        })
        .await;

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("backup");
    let ctx = ctx(&server).await;
    let summary = cmd_export(&ctx, "ws", None, out.to_str().unwrap())
        .await
        .unwrap();

    assert_eq!(summary.written.len(), 3, "{summary:?}");
    assert!(summary.failed.is_empty(), "{summary:?}");
    assert!(summary.warnings.is_empty(), "{summary:?}");
    for file in [
        "General/0a1b2c3d.md",
        "General/4e5f6a7b/README.md",
        "General/4e5f6a7b/Child.md",
    ] {
        let text = std::fs::read_to_string(out.join(file)).unwrap();
        assert!(text.contains("body text"), "{file}: {text}");
    }
}

#[tokio::test]
async fn export_of_one_page_sends_no_request_when_its_view_id_is_not_a_uuid() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(folder(json!([
                {"view_id": "../../../user/profile", "name": "Note", "layout": 0, "children": []}
            ])));
        })
        .await;
    let requests = server
        .mock_async(|when, then| {
            when.path_excludes("/folder");
            then.status(200)
                .json_body(page_view(&paragraphs_update(&["body text"])));
        })
        .await;

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("note.md");
    let ctx = ctx(&server).await;
    let error = cmd_export(&ctx, "ws", Some("General/Note"), out.to_str().unwrap())
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("not a UUID"), "{error}");
    assert_eq!(requests.calls_async().await, 0);
    assert!(!out.exists());
}

#[tokio::test]
async fn page_and_collab_fetches_send_no_request_for_an_id_that_is_not_a_uuid() {
    let server = MockServer::start_async().await;
    let requests = server
        .mock_async(|when, then| {
            when.path_includes("/");
            then.status(200).json_body(ok(json!({})));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("token".into())).await;

    for hostile in [
        "../../..",
        "..%2F..%2Fuser",
        "page?x=1",
        "page#frag",
        "",
        "00000000-0000-4000-8000-00000000000g",
        "00000000-0000-4000-8000-000000000001/move",
    ] {
        let error = fetch_page_markdown(&client, "ws", hostile, Some("T"), 2, 0.0)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("not a UUID"), "{hostile}: {error}");
        let (markdown, attempts) = fetch_collab_markdown(&client, "ws", hostile, Some("T")).await;
        assert!(markdown.is_none(), "{hostile}");
        assert!(
            attempts[0].contains("not a UUID"),
            "{hostile}: {attempts:?}"
        );
    }
    assert_eq!(requests.calls_async().await, 0);
}
