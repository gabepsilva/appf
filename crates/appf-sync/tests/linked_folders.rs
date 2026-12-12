#![cfg(unix)]

use std::collections::BTreeSet;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use appf_core::{AppFlowyClient, Ctx};
use appf_sync::export::{ExportManifest, MANIFEST_FILE_NAME};
use appf_sync::{cmd_export, ExportSummary};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{Array, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

const ALPHA: &str = "00000000-0000-4000-8000-0000000000a1";
const FOLDER: &str = "00000000-0000-4000-8000-0000000000a2";
const INNER: &str = "00000000-0000-4000-8000-0000000000a3";
const DEEP: &str = "00000000-0000-4000-8000-0000000000a4";
const BOTTOM: &str = "00000000-0000-4000-8000-0000000000a5";
const OMEGA: &str = "00000000-0000-4000-8000-0000000000a6";
const NOTE: &str = "00000000-0000-4000-8000-0000000000a7";

const ALL_FILES: [&str; 7] = [
    "General/Alpha.md",
    "General/Folder/Deep/Bottom.md",
    "General/Folder/Deep/README.md",
    "General/Folder/Inner.md",
    "General/Folder/README.md",
    "General/Omega.md",
    "Other/Note.md",
];
const FILES_OUTSIDE_FOLDER: [&str; 3] = ["General/Alpha.md", "General/Omega.md", "Other/Note.md"];
const PAGES_OUTSIDE_FOLDER: [&str; 3] = [ALPHA, OMEGA, NOTE];

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "", "data": data})
}

fn page(view_id: &str, name: &str, edited: &str, children: Value) -> Value {
    json!({"view_id": view_id, "name": name, "layout": 0, "last_edited_time": edited,
           "children": children})
}

fn workspace_tree(edited: &str) -> Value {
    let deep = page(DEEP, "Deep", edited, json!([page(BOTTOM, "Bottom", edited, json!([]))]));
    let folder = page(
        FOLDER,
        "Folder",
        edited,
        json!([page(INNER, "Inner", edited, json!([])), deep]),
    );
    ok(json!({"view_id": "ws", "name": "", "children": [
        {"view_id": "s1", "name": "General", "is_space": true, "layout": 0, "children": [
            page(ALPHA, "Alpha", edited, json!([])),
            folder,
            page(OMEGA, "Omega", edited, json!([])),
        ]},
        {"view_id": "s2", "name": "Other", "is_space": true, "layout": 0, "children": [
            page(NOTE, "Note", edited, json!([])),
        ]},
    ]}))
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

struct Run {
    summary: ExportSummary,
    page_fetches: usize,
}

async fn export_while(
    destination: &Path,
    edited: &str,
    during_the_fetches: impl Fn() + Send + Sync + 'static,
) -> Run {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(workspace_tree(edited));
        })
        .await;
    let bytes: Vec<u64> = paragraph_update(&format!("body of {edited}"))
        .iter()
        .map(|b| u64::from(*b))
        .collect();
    let fetches = server
        .mock_async(|when, then| {
            when.method(GET).path_includes("/page-view/").is_true(move |_| {
                during_the_fetches();
                true
            });
            then.status(200)
                .json_body(ok(json!({"data": {"encoded_collab": bytes}})));
        })
        .await;
    let client = AppFlowyClient::new(None, None, server.base_url());
    client.set_access_token(Some("token".into())).await;
    let ctx = Ctx::for_test(client, true, Some("ws".into()));
    let summary = cmd_export(&ctx, "ws", None, destination.to_str().unwrap())
        .await
        .unwrap();
    Run {
        summary,
        page_fetches: fetches.calls_async().await,
    }
}

async fn export(destination: &Path, edited: &str) -> Run {
    export_while(destination, edited, || {}).await
}

struct Sandbox {
    _dir: tempfile::TempDir,
    export: PathBuf,
    outside: PathBuf,
}

fn sandbox() -> Sandbox {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let export = root.join("export");
    let outside = root.join("outside");
    std::fs::create_dir(&export).unwrap();
    std::fs::create_dir(&outside).unwrap();
    Sandbox {
        _dir: dir,
        export,
        outside,
    }
}

async fn exported_sandbox() -> Sandbox {
    let sandbox = sandbox();
    let first = export(&sandbox.export, "t1").await;
    assert_eq!(first.summary.written.len(), ALL_FILES.len());
    assert!(first.summary.failed.is_empty());
    sandbox
}

fn files_with_text(root: &Path) -> Vec<(String, String)> {
    fn walk(root: &Path, folder: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.symlink_metadata().unwrap().is_dir() {
                walk(root, &path, out);
            } else if path.is_file() {
                let name = path.strip_prefix(root).unwrap().display().to_string();
                out.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

fn written_names(run: &Run, destination: &Path) -> BTreeSet<String> {
    run.summary
        .written
        .iter()
        .map(|file| {
            let file = Path::new(file).strip_prefix(destination).unwrap();
            file.display().to_string()
        })
        .collect()
}

fn names(expected: &[&str]) -> BTreeSet<String> {
    expected.iter().map(|name| name.to_string()).collect()
}

fn up_to_date_pages_in_manifest(destination: &Path) -> BTreeSet<String> {
    let text = std::fs::read_to_string(destination.join(MANIFEST_FILE_NAME)).unwrap();
    let manifest: ExportManifest = serde_json::from_str(&text).unwrap();
    manifest
        .pages
        .into_iter()
        .filter(|(_, page)| !page.last_edited_time.is_empty())
        .map(|(view_id, _)| view_id)
        .collect()
}

fn assert_link_is_the_one_failure(run: &Run, link: &Path) {
    let [failure] = run.summary.failed.as_slice() else {
        panic!("one failure expected: {:?}", run.summary.failed);
    };
    assert!(
        failure.starts_with(&format!("failed to create folder '{}'", link.display())),
        "{failure}"
    );
    assert!(failure.contains("Remove or rename the link"), "{failure}");
    assert!(failure.contains("export into a new folder"), "{failure}");
    assert!(run.summary.warnings.is_empty(), "{:?}", run.summary.warnings);
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
}

fn assert_only_pages_outside_folder_were_written(run: &Run, destination: &Path) {
    assert_eq!(written_names(run, destination), names(&FILES_OUTSIDE_FOLDER));
    assert_eq!(run.summary.unchanged, 0);
    assert_eq!(up_to_date_pages_in_manifest(destination), names(&PAGES_OUTSIDE_FOLDER));
}

#[tokio::test]
async fn a_link_to_a_folder_outside_is_not_followed_and_the_other_pages_are_exported() {
    let sandbox = exported_sandbox().await;
    let link = sandbox.export.join("General/Folder");
    std::fs::remove_dir_all(&link).unwrap();
    symlink(&sandbox.outside, &link).unwrap();

    let run = export(&sandbox.export, "t2").await;

    assert_eq!(std::fs::read_dir(&sandbox.outside).unwrap().count(), 0);
    assert_link_is_the_one_failure(&run, &link);
    assert_only_pages_outside_folder_were_written(&run, &sandbox.export);
    assert_eq!(run.page_fetches, PAGES_OUTSIDE_FOLDER.len());
}

#[tokio::test]
async fn a_linked_space_folder_keeps_every_page_below_it_unwritten() {
    let sandbox = exported_sandbox().await;
    let link = sandbox.export.join("General");
    std::fs::remove_dir_all(&link).unwrap();
    std::fs::create_dir_all(sandbox.outside.join("Folder/Deep")).unwrap();
    symlink(&sandbox.outside, &link).unwrap();

    let run = export(&sandbox.export, "t2").await;

    assert!(files_with_text(&sandbox.outside).is_empty());
    assert_link_is_the_one_failure(&run, &link);
    assert_eq!(run.summary.failed_pages, 6);
    assert_eq!(run.summary.to_json()["failed"], 6);
    assert_eq!(written_names(&run, &sandbox.export), names(&["Other/Note.md"]));
    assert_eq!(up_to_date_pages_in_manifest(&sandbox.export), names(&[NOTE]));
}

#[tokio::test]
async fn a_link_deep_in_the_tree_leaves_the_pages_above_it_exported() {
    let sandbox = exported_sandbox().await;
    let link = sandbox.export.join("General/Folder/Deep");
    std::fs::remove_dir_all(&link).unwrap();
    symlink(&sandbox.outside, &link).unwrap();

    let run = export(&sandbox.export, "t2").await;

    assert_eq!(std::fs::read_dir(&sandbox.outside).unwrap().count(), 0);
    assert_link_is_the_one_failure(&run, &link);
    let mut expected = names(&FILES_OUTSIDE_FOLDER);
    expected.extend(names(&["General/Folder/README.md", "General/Folder/Inner.md"]));
    assert_eq!(written_names(&run, &sandbox.export), expected);
}

#[tokio::test]
async fn a_dangling_link_is_reported_and_its_target_is_not_created() {
    let sandbox = exported_sandbox().await;
    let link = sandbox.export.join("General/Folder");
    let never = sandbox.outside.join("never");
    std::fs::remove_dir_all(&link).unwrap();
    symlink(&never, &link).unwrap();

    let run = export(&sandbox.export, "t2").await;

    assert!(never.symlink_metadata().is_err());
    assert_link_is_the_one_failure(&run, &link);
    assert_only_pages_outside_folder_were_written(&run, &sandbox.export);
}

#[tokio::test]
async fn a_link_to_a_folder_inside_the_destination_is_not_followed() {
    let sandbox = exported_sandbox().await;
    let link = sandbox.export.join("General/Folder");
    std::fs::remove_dir_all(&link).unwrap();
    symlink(sandbox.export.join("Other"), &link).unwrap();

    let run = export(&sandbox.export, "t2").await;

    assert_link_is_the_one_failure(&run, &link);
    assert_only_pages_outside_folder_were_written(&run, &sandbox.export);
    let in_other: Vec<_> = std::fs::read_dir(sandbox.export.join("Other"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(in_other, ["Note.md"]);
}

#[tokio::test]
async fn unchanged_pages_below_a_link_are_a_failure_and_keep_their_files_once_it_is_gone() {
    let sandbox = exported_sandbox().await;
    let link = sandbox.export.join("General/Folder");
    let moved = sandbox.outside.join("moved");
    std::fs::rename(&link, &moved).unwrap();
    symlink(&moved, &link).unwrap();
    let before = files_with_text(&moved);

    let run = export(&sandbox.export, "t1").await;

    assert_eq!(files_with_text(&moved), before);
    assert_link_is_the_one_failure(&run, &link);
    assert!(run.summary.written.is_empty(), "{:?}", run.summary.written);
    assert_eq!(run.summary.unchanged, PAGES_OUTSIDE_FOLDER.len());
    assert_eq!(up_to_date_pages_in_manifest(&sandbox.export), names(&PAGES_OUTSIDE_FOLDER));

    std::fs::remove_file(&link).unwrap();
    let after_the_link_is_gone = export(&sandbox.export, "t1").await;

    assert!(after_the_link_is_gone.summary.failed.is_empty());
    assert_eq!(after_the_link_is_gone.summary.written.len(), 4);
    assert_eq!(after_the_link_is_gone.summary.unchanged, 3);
    let mut files: Vec<String> = files_with_text(&sandbox.export)
        .into_iter()
        .map(|(file, _)| file)
        .collect();
    files.retain(|file| file != MANIFEST_FILE_NAME);
    assert_eq!(files, ALL_FILES);
}

#[tokio::test]
async fn a_folder_swapped_for_a_link_while_pages_are_fetched_is_not_followed() {
    let sandbox = exported_sandbox().await;
    let link = sandbox.export.join("General/Folder");
    let moved = sandbox.outside.join("moved");
    let before = files_with_text(&link);
    let swap = {
        let (link, moved) = (link.clone(), moved.clone());
        let once = std::sync::Once::new();
        move || {
            once.call_once(|| {
                std::fs::rename(&link, &moved).unwrap();
                symlink(&moved, &link).unwrap();
            })
        }
    };

    let run = export_while(&sandbox.export, "t2", swap).await;

    assert_eq!(run.page_fetches, ALL_FILES.len());
    assert_eq!(files_with_text(&moved), before);
    assert_link_is_the_one_failure(&run, &link);
    assert_only_pages_outside_folder_were_written(&run, &sandbox.export);
}

#[tokio::test]
async fn an_unchanged_page_in_a_folder_swapped_for_a_link_during_the_run_is_not_recorded() {
    let sandbox = exported_sandbox().await;
    std::fs::remove_file(sandbox.export.join("Other/Note.md")).unwrap();
    let link = sandbox.export.join("General");
    let moved = sandbox.outside.join("moved");
    let swap = {
        let (link, moved) = (link.clone(), moved.clone());
        let once = std::sync::Once::new();
        move || {
            once.call_once(|| {
                std::fs::rename(&link, &moved).unwrap();
                symlink(&moved, &link).unwrap();
            })
        }
    };

    let run = export_while(&sandbox.export, "t1", swap).await;

    assert_eq!(run.page_fetches, ALL_FILES.len());
    assert_link_is_the_one_failure(&run, &link);
    assert_eq!(run.summary.unchanged, 0);
    assert_eq!(up_to_date_pages_in_manifest(&sandbox.export), names(&[NOTE]));
}

#[tokio::test]
async fn a_destination_that_is_a_link_or_sits_below_one_still_works() {
    let sandbox = sandbox();
    let itself = sandbox.export.join("itself");
    let parent = sandbox.export.join("parent");
    let real = sandbox.outside.join("real");
    std::fs::create_dir(&real).unwrap();
    symlink(&real, &itself).unwrap();
    symlink(&sandbox.outside, &parent).unwrap();

    for destination in [itself, parent.join("below")] {
        let first = export(&destination, "t1").await;
        assert!(first.summary.failed.is_empty(), "{:?}", first.summary.failed);
        assert_eq!(written_names(&first, &destination), names(&ALL_FILES));

        let second = export(&destination, "t1").await;
        assert!(second.summary.failed.is_empty(), "{:?}", second.summary.failed);
        assert_eq!(second.summary.unchanged, ALL_FILES.len());
    }
}

#[tokio::test]
async fn an_export_again_into_plain_folders_writes_changed_pages_and_skips_the_others() {
    let sandbox = exported_sandbox().await;

    let unchanged = export(&sandbox.export, "t1").await;
    assert_eq!(unchanged.summary.unchanged, ALL_FILES.len());
    assert!(unchanged.summary.written.is_empty());
    assert!(unchanged.summary.failed.is_empty());

    let changed = export(&sandbox.export, "t2").await;
    assert_eq!(changed.summary.unchanged, 0);
    assert!(changed.summary.failed.is_empty());
    assert_eq!(written_names(&changed, &sandbox.export), names(&ALL_FILES));
    for (file, text) in files_with_text(&sandbox.export) {
        assert!(file == MANIFEST_FILE_NAME || text.contains("body of t2"), "{file}");
    }
}

#[tokio::test]
async fn a_page_file_and_a_manifest_that_are_links_are_still_replaced_by_plain_files() {
    let sandbox = exported_sandbox().await;
    for name in ["General/Alpha.md", MANIFEST_FILE_NAME] {
        let file = sandbox.export.join(name);
        let kept = sandbox.outside.join(file.file_name().unwrap());
        std::fs::rename(&file, &kept).unwrap();
        symlink(&kept, &file).unwrap();
    }
    let before = files_with_text(&sandbox.outside);

    let run = export(&sandbox.export, "t2").await;

    assert!(run.summary.failed.is_empty(), "{:?}", run.summary.failed);
    assert_eq!(files_with_text(&sandbox.outside), before);
    for name in ["General/Alpha.md", MANIFEST_FILE_NAME] {
        let metadata = sandbox.export.join(name).symlink_metadata().unwrap();
        assert!(metadata.is_file(), "{name}");
    }
}
