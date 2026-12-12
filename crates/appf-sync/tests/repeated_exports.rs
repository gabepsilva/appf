use std::path::Path;

use appf_core::{AppFlowyClient, Ctx};
use appf_sync::export::MANIFEST_FILE_NAME;
use appf_sync::{cmd_export, ExportSummary};
use httpmock::prelude::*;
use serde_json::{json, Value};
use yrs::{Array, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

const A: &str = "00000000-0000-4000-8000-0000000000a1";
const B: &str = "00000000-0000-4000-8000-0000000000a2";
const C: &str = "00000000-0000-4000-8000-0000000000a3";
const D: &str = "00000000-0000-4000-8000-0000000000a4";

fn ok(data: Value) -> Value {
    json!({"code": 0, "message": "", "data": data})
}

fn page(view_id: &str, name: &str, edited: &str, children: &[Value]) -> Value {
    json!({"view_id": view_id, "name": name, "layout": 0, "last_edited_time": edited,
           "children": children})
}

fn space(name: &str, children: &[Value]) -> Value {
    json!({"view_id": format!("space-{name}"), "name": name, "is_space": true, "layout": 0,
           "children": children})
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
        let bytes: Vec<u64> = paragraph_update(self.text).iter().map(|b| u64::from(*b)).collect();
        for view_id in [A, B, C, D] {
            let broken = view_id == self.broken;
            let body = ok(json!({"data": {"encoded_collab": bytes}}));
            server
                .mock_async(|when, then| {
                    when.method(GET).path_includes(format!("/page-view/{view_id}"));
                    if broken {
                        then.status(404).json_body(json!({"code": 1, "message": "gone"}));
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
                out.push(path.strip_prefix(root).unwrap().display().to_string());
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

    assert_eq!((swapped.written.len(), swapped.unchanged), (0, 4), "{swapped:?}");
    assert_eq!(files(destination.path()), expected);
}

#[tokio::test]
async fn spaces_with_the_same_name_keep_their_folders() {
    let destination = tempfile::tempdir().unwrap();
    let one = space("General", &[page(A, "One", "t1", &[])]);
    let two = space("General", &[page(B, "Two", "t1", &[])]);
    export(&[one.clone(), two.clone()]).write_to(destination.path()).await;
    let expected = ["General (2)/Two.md", "General/One.md"];
    assert_eq!(files(destination.path()), expected);

    let swapped = export(&[two, one]).write_to(destination.path()).await;

    assert_eq!((swapped.written.len(), swapped.unchanged), (0, 2), "{swapped:?}");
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
    assert_eq!((failed.written.len(), failed.failed_pages), (1, 1), "{failed:?}");

    let later = Export {
        text: "third",
        ..export(&spaces)
    }
    .write_to(destination.path())
    .await;

    assert_eq!((later.written.len(), later.unchanged), (1, 1), "{later:?}");
    assert_eq!(files(destination.path()), ["General/Other.md", "General/Page.md"]);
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
        ["One/Inner.md", "One/README.md", "Two/Inner.md", "Two/README.md"]
    );
}

#[tokio::test]
async fn names_that_differ_only_in_case_get_different_files_on_every_disk() {
    let destination = tempfile::tempdir().unwrap();
    let spaces = [space("General", &[page(A, "Page", "t1", &[]), page(B, "page", "t1", &[])])];

    for _ in 0..2 {
        export(&spaces).write_to(destination.path()).await;
        assert_eq!(files(destination.path()), ["General/Page.md", "General/page (2).md"]);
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
