use std::path::Path;

use appf_core::{AppFlowyClient, Ctx};
use appf_sync::export::{ExportManifest, MANIFEST_FILE_NAME};
use appf_sync::{cmd_export, ExportSummary};
use httpmock::prelude::*;
use serde_json::{json, Value};

mod common;

use common::{ok, paragraph_update};

const A: &str = "00000000-0000-4000-8000-0000000000a1";
const B: &str = "00000000-0000-4000-8000-0000000000a2";
const C: &str = "00000000-0000-4000-8000-0000000000a3";
const D: &str = "00000000-0000-4000-8000-0000000000a4";

fn page(view_id: &str, name: &str, edited: &str, children: &[Value]) -> Value {
    json!({"view_id": view_id, "name": name, "layout": 0, "last_edited_time": edited,
           "children": children})
}

fn space(name: &str, children: &[Value]) -> Value {
    json!({"view_id": format!("space-{name}"), "name": name, "is_space": true, "layout": 0,
           "children": children})
}

struct Export<'a> {
    spaces: &'a [Value],
    path: Option<&'a str>,
    broken: &'a str,
    text: &'a str,
}

impl Export<'_> {
    async fn write_to(&self, destination: &Path) -> ExportSummary {
        let server = MockServer::start_async().await;
        let tree = ok(json!({"view_id": "ws", "name": "", "children": self.spaces}));
        server
            .mock_async(|when, then| {
                when.method(GET).path("/api/workspace/ws/folder");
                then.status(200).json_body(tree);
            })
            .await;
        let bytes: Vec<u64> = paragraph_update(self.text)
            .iter()
            .map(|b| u64::from(*b))
            .collect();
        for view_id in [A, B, C, D] {
            let broken = view_id == self.broken;
            let body = ok(json!({"data": {"encoded_collab": bytes}}));
            server
                .mock_async(|when, then| {
                    when.method(GET)
                        .path_includes(format!("/page-view/{view_id}"));
                    if broken {
                        then.status(404)
                            .json_body(json!({"code": 1, "message": "gone"}));
                    } else {
                        then.status(200).json_body(body);
                    }
                })
                .await;
        }
        let client = AppFlowyClient::new(None, None, server.base_url());
        client.set_access_token(Some("token".into())).await;
        let ctx = Ctx::for_test(client, true, Some("ws".into()));
        cmd_export(&ctx, "ws", self.path, destination.to_str().unwrap())
            .await
            .unwrap()
    }
}

fn export(spaces: &[Value]) -> Export<'_> {
    Export {
        spaces,
        path: None,
        broken: "",
        text: "body",
    }
}

fn files(root: &Path) -> Vec<String> {
    fn walk(root: &Path, folder: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if !path.ends_with(MANIFEST_FILE_NAME) {
                let below_root = path.strip_prefix(root).unwrap();
                let parts: Vec<_> = below_root.iter().map(|p| p.to_str().unwrap()).collect();
                out.push(parts.join("/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

#[tokio::test]
async fn pages_and_folders_with_the_same_name_keep_their_files_in_every_run() {
    let destination = tempfile::tempdir().unwrap();
    let spaces = [space(
        "General",
        &[
            page(A, "Page", "t1", &[]),
            page(B, "Page", "t1", &[]),
            page(C, "Folder", "t1", &[page(D, "Inner", "t1", &[])]),
        ],
    )];
    let first = export(&spaces).write_to(destination.path()).await;
    assert_eq!(first.written.len(), 4, "{first:?}");
    let expected = files(destination.path());

    for _ in 0..3 {
        let again = export(&spaces).write_to(destination.path()).await;
        assert_eq!((again.written.len(), again.unchanged), (0, 4), "{again:?}");
        assert_eq!(files(destination.path()), expected);
    }
}

#[tokio::test]
async fn folders_with_the_same_name_stay_apart_when_their_order_changes() {
    let destination = tempfile::tempdir().unwrap();
    let one = page(A, "Folder", "t1", &[page(B, "Inner", "t1", &[])]);
    let two = page(C, "Folder", "t1", &[page(D, "Inner", "t1", &[])]);
    let spaces = [space("General", &[one.clone(), two.clone()])];
    export(&spaces).write_to(destination.path()).await;
    let expected = [
        "General/Folder (2)/Inner.md",
        "General/Folder (2)/README.md",
        "General/Folder/Inner.md",
        "General/Folder/README.md",
    ];
    assert_eq!(files(destination.path()), expected);

    let spaces = [space("General", &[two, one])];
    let swapped = export(&spaces).write_to(destination.path()).await;

    assert_eq!(
        (swapped.written.len(), swapped.unchanged),
        (0, 4),
        "{swapped:?}"
    );
    assert_eq!(files(destination.path()), expected);
}

#[tokio::test]
async fn spaces_with_the_same_name_keep_their_folders() {
    let destination = tempfile::tempdir().unwrap();
    let one = space("General", &[page(A, "One", "t1", &[])]);
    let two = space("General", &[page(B, "Two", "t1", &[])]);
    export(&[one.clone(), two.clone()])
        .write_to(destination.path())
        .await;
    let expected = ["General (2)/Two.md", "General/One.md"];
    assert_eq!(files(destination.path()), expected);

    let swapped = export(&[two, one]).write_to(destination.path()).await;

    assert_eq!(
        (swapped.written.len(), swapped.unchanged),
        (0, 2),
        "{swapped:?}"
    );
    assert_eq!(files(destination.path()), expected);
}

#[tokio::test]
async fn a_new_folder_does_not_mix_with_an_earlier_one_of_the_same_name() {
    let destination = tempfile::tempdir().unwrap();
    let old = page(A, "Folder", "t1", &[page(B, "Inner", "t1", &[])]);
    export(&[space("General", std::slice::from_ref(&old))])
        .write_to(destination.path())
        .await;
    let new = page(C, "Folder", "t1", &[page(D, "Inner", "t1", &[])]);

    let run = export(&[space("General", &[new, old])])
        .write_to(destination.path())
        .await;

    assert_eq!((run.written.len(), run.unchanged), (2, 2), "{run:?}");
    assert_eq!(
        files(destination.path()),
        [
            "General/Folder (2)/Inner.md",
            "General/Folder (2)/README.md",
            "General/Folder/Inner.md",
            "General/Folder/README.md",
        ]
    );
}

#[tokio::test]
async fn a_page_that_failed_once_is_written_over_its_own_file_later() {
    let destination = tempfile::tempdir().unwrap();
    let at = |edited: &str| {
        let pages = [page(A, "Page", edited, &[]), page(B, "Other", edited, &[])];
        [space("General", &pages)]
    };
    export(&at("t1")).write_to(destination.path()).await;

    let spaces = at("t2");
    let failed = Export {
        broken: A,
        text: "second",
        ..export(&spaces)
    }
    .write_to(destination.path())
    .await;
    assert_eq!(
        (failed.written.len(), failed.failed_pages),
        (1, 1),
        "{failed:?}"
    );

    let later = Export {
        text: "third",
        ..export(&spaces)
    }
    .write_to(destination.path())
    .await;

    assert_eq!((later.written.len(), later.unchanged), (2, 0), "{later:?}");
    assert_eq!(
        files(destination.path()),
        ["General/Other.md", "General/Page.md"]
    );
    let text = std::fs::read_to_string(destination.path().join("General/Page.md")).unwrap();
    assert!(text.contains("third"), "{text}");
}

#[tokio::test]
async fn exports_of_different_pages_into_one_folder_do_not_forget_each_other() {
    let destination = tempfile::tempdir().unwrap();
    let spaces = [space(
        "General",
        &[
            page(A, "One", "t1", &[page(B, "Inner", "t1", &[])]),
            page(C, "Two", "t1", &[page(D, "Inner", "t1", &[])]),
        ],
    )];
    let only = |path| Export {
        path: Some(path),
        ..export(&spaces)
    };
    only("General/One").write_to(destination.path()).await;
    only("General/Two").write_to(destination.path()).await;

    let again = only("General/One").write_to(destination.path()).await;

    assert_eq!((again.written.len(), again.unchanged), (0, 2), "{again:?}");
    assert_eq!(
        files(destination.path()),
        [
            "One/Inner.md",
            "One/README.md",
            "Two/Inner.md",
            "Two/README.md"
        ]
    );
}

#[tokio::test]
async fn names_that_differ_only_in_case_get_different_files_on_every_disk() {
    let destination = tempfile::tempdir().unwrap();
    let spaces = [space(
        "General",
        &[page(A, "Page", "t1", &[]), page(B, "page", "t1", &[])],
    )];

    for _ in 0..2 {
        export(&spaces).write_to(destination.path()).await;
        assert_eq!(
            files(destination.path()),
            ["General/Page.md", "General/page (2).md"]
        );
    }
}

#[tokio::test]
async fn a_name_as_long_as_the_disk_allows_is_written() {
    let destination = tempfile::tempdir().unwrap();
    let name = "n".repeat(252);
    let spaces = [space("General", &[page(A, &name, "t1", &[])])];

    let run = export(&spaces).write_to(destination.path()).await;

    assert_eq!(run.failed, Vec::<String>::new());
    assert_eq!(files(destination.path()), [format!("General/{name}.md")]);
}

#[test]
fn an_empty_destination_is_refused() {
    let error = appf_sync::export::prepare_destination_directory("", "ws").unwrap_err();
    assert!(error.to_string().contains("-o needs"), "{error}");
}

fn one_page(edited: &str) -> [Value; 1] {
    [space("General", &[page(A, "Page", edited, &[])])]
}

async fn export_text(destination: &Path, edited: &str, text: &str) -> ExportSummary {
    let spaces = one_page(edited);
    let run = Export {
        text,
        ..export(&spaces)
    }
    .write_to(destination)
    .await;
    assert_eq!(
        (run.failed_pages, run.written.len() + run.unchanged),
        (0, 1),
        "{run:?}"
    );
    run
}

fn read(root: &Path, file: &str) -> String {
    std::fs::read_to_string(root.join(file)).unwrap()
}

fn change_by_hand(root: &Path, file: &str, text: &str) {
    std::fs::write(root.join(file), text).unwrap();
}

fn read_manifest(root: &Path) -> ExportManifest {
    serde_json::from_str(&read(root, MANIFEST_FILE_NAME)).unwrap()
}

fn write_manifest(root: &Path, manifest: &ExportManifest) {
    let text = serde_json::to_string_pretty(manifest).unwrap();
    std::fs::write(root.join(MANIFEST_FILE_NAME), text).unwrap();
}

fn make_manifest_of_an_earlier_version(root: &Path) {
    let mut manifest = read_manifest(root);
    for page in manifest.pages.values_mut() {
        page.text_digest = None;
    }
    write_manifest(root, &manifest);
    assert!(!read(root, MANIFEST_FILE_NAME).contains("text_digest"));
}

fn set_modified(file: &Path, seconds: u64) {
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    let file = std::fs::File::options().append(true).open(file).unwrap();
    file.set_modified(time).unwrap();
}

#[tokio::test]
async fn a_changed_text_is_written_when_the_edited_time_stays_the_same() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "first").await;

    let run = export_text(root, "t1", "second").await;

    assert_eq!((run.written.len(), run.unchanged), (1, 0), "{run:?}");
    assert_eq!(run.warnings, Vec::<String>::new());
    assert_eq!(read(root, "General/Page.md"), "# Page\n\nsecond\n");
    assert_eq!(files(root), ["General/Page.md"]);
}

#[tokio::test]
async fn a_page_with_the_same_text_leaves_its_file_alone_whatever_the_edited_time() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "body").await;
    let file = root.join("General/Page.md");
    set_modified(&file, 1_000_000);
    let before = file.metadata().unwrap().modified().unwrap();

    for edited in ["t1", "t2"] {
        let run = export_text(root, edited, "body").await;

        assert_eq!((run.written.len(), run.unchanged), (0, 1), "{run:?}");
        assert_eq!(file.metadata().unwrap().modified().unwrap(), before);
    }
    assert_eq!(read_manifest(root).pages[A].last_edited_time, "t2");
}

#[tokio::test]
async fn a_manifest_of_an_earlier_version_leaves_the_same_text_alone_and_is_brought_up_to_date() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "body").await;
    let complete = read_manifest(root);
    make_manifest_of_an_earlier_version(root);

    let run = export_text(root, "t1", "body").await;

    assert_eq!((run.written.len(), run.unchanged), (0, 1), "{run:?}");
    assert_eq!(files(root), ["General/Page.md"]);
    assert_eq!(read_manifest(root), complete);
}

#[tokio::test]
async fn a_manifest_names_its_files_in_the_same_way_on_every_system() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();

    let first = export_text(root, "t1", "body").await;

    let file = root.join("General").join("Page.md").display().to_string();
    assert_eq!(first.written, [file]);
    let paths: Vec<String> = read_manifest(root)
        .pages
        .into_values()
        .map(|page| page.path)
        .collect();
    assert_eq!(paths, ["General/Page.md"]);
}

#[tokio::test]
async fn a_manifest_with_windows_paths_still_finds_its_files() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "body").await;
    let portable = read_manifest(root);
    let mut windows = portable.clone();
    for page in windows.pages.values_mut() {
        page.path = page.path.replace('/', "\\");
    }
    write_manifest(root, &windows);

    let same = export_text(root, "t1", "body").await;
    let saved_again = read_manifest(root);
    write_manifest(root, &windows);
    let changed = export_text(root, "t1", "second").await;

    assert_eq!((same.written.len(), same.unchanged), (0, 1), "{same:?}");
    assert_eq!(saved_again, portable);
    let file = root.join("General").join("Page.md").display().to_string();
    assert_eq!(changed.written, [file]);
    assert_eq!(files(root), ["General/Page.md"]);
}

#[tokio::test]
async fn a_manifest_of_an_earlier_version_does_not_hide_a_changed_text() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "first").await;
    make_manifest_of_an_earlier_version(root);

    let run = export_text(root, "t1", "second").await;

    assert_eq!((run.written.len(), run.unchanged), (1, 0), "{run:?}");
    assert_eq!(run.warnings, Vec::<String>::new());
    assert_eq!(read(root, "General/Page.md"), "# Page\n\nsecond\n");
    assert_eq!(files(root), ["General/Page.md"]);
}

#[tokio::test]
async fn a_file_changed_after_the_manifest_of_an_earlier_version_is_kept_as_a_copy() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "body").await;
    make_manifest_of_an_earlier_version(root);
    set_modified(&root.join(MANIFEST_FILE_NAME), 1_000_000);
    change_by_hand(root, "General/Page.md", "by hand");

    let run = export_text(root, "t1", "body").await;

    assert_eq!((run.written.len(), run.warnings.len()), (1, 1), "{run:?}");
    assert_eq!(read(root, "General/Page.md"), "# Page\n\nbody\n");
    assert_eq!(read(root, "General/Page.md.local-copy"), "by hand");
}

#[tokio::test]
async fn a_file_changed_by_hand_stays_while_the_page_does_not_change() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "body").await;
    change_by_hand(root, "General/Page.md", "by hand");

    for edited in ["t1", "t1", "t2"] {
        let run = export_text(root, edited, "body").await;

        assert_eq!((run.written.len(), run.unchanged), (0, 1), "{run:?}");
        assert_eq!(run.warnings, Vec::<String>::new());
        assert_eq!(read(root, "General/Page.md"), "by hand");
        assert_eq!(files(root), ["General/Page.md"]);
    }
}

#[tokio::test]
async fn a_file_changed_by_hand_is_kept_as_a_copy_when_the_page_changed_too() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "first").await;
    change_by_hand(root, "General/Page.md", "by hand");
    export_text(root, "t1", "first").await;

    let run = export_text(root, "t1", "second").await;

    assert_eq!((run.written.len(), run.unchanged), (1, 0), "{run:?}");
    let file = root.join("General").join("Page.md").display().to_string();
    assert_eq!(
        run.warnings,
        [format!(
            "'{file}' was changed on disk after the last export, and its text is not the text of \
             the page in AppFlowy. The page was written to that file; the changed text was kept \
             in '{file}.local-copy'."
        )]
    );
    assert_eq!(read(root, "General/Page.md"), "# Page\n\nsecond\n");
    assert_eq!(read(root, "General/Page.md.local-copy"), "by hand");

    let quiet = export_text(root, "t1", "second").await;
    assert_eq!((quiet.unchanged, quiet.warnings.len()), (1, 0), "{quiet:?}");

    change_by_hand(root, "General/Page.md", "by hand again");
    export_text(root, "t2", "third").await;
    assert_eq!(read(root, "General/Page.md"), "# Page\n\nthird\n");
    assert_eq!(read(root, "General/Page.md.local-copy"), "by hand");
    assert_eq!(read(root, "General/Page.md.local-copy-2"), "by hand again");
}

#[tokio::test]
async fn a_file_changed_by_hand_to_the_new_text_of_the_page_makes_no_copy() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "first").await;
    change_by_hand(root, "General/Page.md", "# Page\n\nsecond\n");

    let run = export_text(root, "t1", "second").await;

    assert_eq!((run.unchanged, run.warnings.len()), (1, 0), "{run:?}");
    assert_eq!(files(root), ["General/Page.md"]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_where_the_local_copy_belongs_is_not_written_through() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path().join("export");
    let outside = sandbox.path().join("outside.txt");
    std::fs::write(&outside, "private").unwrap();
    export_text(&root, "t1", "first").await;
    change_by_hand(&root, "General/Page.md", "by hand");
    std::os::unix::fs::symlink(&outside, root.join("General/Page.md.local-copy")).unwrap();

    export_text(&root, "t1", "second").await;

    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "private");
    assert_eq!(read(&root, "General/Page.md.local-copy-2"), "by hand");
}

#[tokio::test]
async fn a_deleted_file_is_written_again() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "body").await;
    std::fs::remove_file(root.join("General/Page.md")).unwrap();

    let run = export_text(root, "t1", "body").await;

    assert_eq!((run.written.len(), run.unchanged), (1, 0), "{run:?}");
    assert_eq!(read(root, "General/Page.md"), "# Page\n\nbody\n");
}

#[tokio::test]
async fn a_page_that_cannot_be_fetched_is_a_failure_and_never_unchanged() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    export_text(root, "t1", "body").await;
    let spaces = one_page("t1");

    let failed = Export {
        broken: A,
        ..export(&spaces)
    }
    .write_to(root)
    .await;

    assert_eq!(
        (failed.failed_pages, failed.unchanged),
        (1, 0),
        "{failed:?}"
    );
    assert_eq!(read(root, "General/Page.md"), "# Page\n\nbody\n");
    assert_eq!(export_text(root, "t1", "body").await.unchanged, 1);
}

#[tokio::test]
async fn a_page_with_a_name_windows_reserves_gets_another_file_name() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    let pages = [
        page(A, "CON", "t1", &[]),
        page(B, "aux", "t1", &[page(C, "Nul.txt", "t1", &[])]),
    ];
    let spaces = [space("General", &pages)];

    for _ in 0..2 {
        export(&spaces).write_to(root).await;
        assert_eq!(
            files(root),
            [
                "General/CON_.md",
                "General/aux_/Nul_.txt.md",
                "General/aux_/README.md"
            ]
        );
    }
}

#[tokio::test]
async fn a_reserved_name_written_by_an_earlier_version_keeps_its_place() {
    let destination = tempfile::tempdir().unwrap();
    let root = destination.path();
    let pages = [
        page(A, "CON", "t1", &[]),
        page(B, "aux", "t1", &[page(C, "In", "t1", &[])]),
    ];
    let spaces = [space("General", &pages)];
    export(&spaces).write_to(root).await;
    std::fs::rename(root.join("General/CON_.md"), root.join("General/CON.md")).unwrap();
    std::fs::rename(root.join("General/aux_"), root.join("General/aux")).unwrap();
    let mut manifest = read_manifest(root);
    for page in manifest.pages.values_mut() {
        page.path = page.path.replace('_', "");
    }
    write_manifest(root, &manifest);

    let same = export(&spaces).write_to(root).await;
    let changed = Export {
        text: "second",
        ..export(&spaces)
    }
    .write_to(root)
    .await;

    assert_eq!(
        (same.unchanged, changed.written.len()),
        (3, 3),
        "{same:?} {changed:?}"
    );
    assert_eq!(
        files(root),
        [
            "General/CON.md",
            "General/aux/In.md",
            "General/aux/README.md"
        ]
    );
}

#[tokio::test]
async fn one_page_with_a_reserved_name_gets_another_file_name_in_a_folder() {
    let destination = tempfile::tempdir().unwrap();
    let spaces = [space("General", &[page(A, "CON", "t1", &[])])];
    let run = Export {
        path: Some("General/CON"),
        ..export(&spaces)
    }
    .write_to(destination.path())
    .await;
    assert_eq!(run.path, destination.path().join("CON_.md"));
}
