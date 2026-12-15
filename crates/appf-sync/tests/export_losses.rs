use std::path::Path;

use appf_sync::{cmd_export, Cmd, ExportSummary};
use clap::Subcommand;
use httpmock::prelude::*;
use httpmock::Mock;
use serde_json::{json, Value};
use yrs::{
    Any, Array, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, Text, TextPrelim, Transact,
};

const PLAN: &str = "00000000-0000-4000-8000-0000000000a1";
const IDEAS: &str = "00000000-0000-4000-8000-0000000000a2";
const ELSEWHERE: &str = "00000000-0000-4000-8000-0000000000a3";
const DELETED: &str = "00000000-0000-4000-8000-0000000000a4";

enum Block {
    Paragraph(&'static str),
    Callout(&'static str),
    PageMention(&'static str),
}

use Block::{Callout, PageMention, Paragraph};

mod common;

use common::{ctx, ok};

fn page_view(content: &[Block]) -> Value {
    let doc = Doc::new();
    let data = doc.get_or_insert_map("data");
    let mut txn = doc.transact_mut();
    let document = data.insert(&mut txn, "document", MapPrelim::default());
    document.insert(&mut txn, "page_id", "root");
    let blocks = document.insert(&mut txn, "blocks", MapPrelim::default());
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let texts = meta.insert(&mut txn, "text_map", MapPrelim::default());
    let root = blocks.insert(&mut txn, "root", MapPrelim::default());
    root.insert(&mut txn, "ty", "page");
    root.insert(&mut txn, "data", "{}");
    root.insert(&mut txn, "children", "c_root");
    let order = children.insert(&mut txn, "c_root", ArrayPrelim::default());
    for (index, block) in content.iter().enumerate() {
        let id = format!("b{index}");
        let ty = if matches!(block, Callout(_)) {
            "callout"
        } else {
            "paragraph"
        };
        let entry = blocks.insert(&mut txn, id.clone(), MapPrelim::default());
        entry.insert(&mut txn, "ty", ty);
        entry.insert(&mut txn, "data", "{}");
        entry.insert(&mut txn, "children", format!("c_{id}"));
        entry.insert(&mut txn, "external_id", format!("t_{id}"));
        order.push_back(&mut txn, id.as_str());
        children.insert(&mut txn, format!("c_{id}"), ArrayPrelim::default());
        let text = texts.insert(&mut txn, format!("t_{id}"), TextPrelim::new(""));
        match block {
            Paragraph(words) | Callout(words) => text.insert(&mut txn, 0, words),
            PageMention(target) => {
                let mention =
                    Any::from_json(&json!({"type": "page", "page_id": target}).to_string())
                        .unwrap();
                text.insert_with_attributes(
                    &mut txn,
                    0,
                    "$",
                    [("mention".into(), mention)].into_iter().collect(),
                );
            }
        }
    }
    drop(txn);
    let update = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    let bytes: Vec<u64> = update.iter().map(|b| u64::from(*b)).collect();
    ok(json!({"data": {"encoded_collab": bytes}}))
}

async fn serve_folder(server: &MockServer, ideas_edited_at: i64) -> Mock<'_> {
    serve_folder_with(server, ideas_edited_at, "Page elsewhere").await
}

async fn serve_folder_with<'a>(
    server: &'a MockServer,
    ideas_edited_at: i64,
    elsewhere: &str,
) -> Mock<'a> {
    let page = |id: &str, name: &str, edited_at: i64| {
        json!({"view_id": id, "name": name, "layout": 0, "children": [],
               "last_edited_time": edited_at.to_string()})
    };
    let tree = ok(json!({"view_id": "ws", "name": "", "children": [
        {"view_id": "s1", "name": "Work", "is_space": true, "layout": 0, "children": [
            page(PLAN, "Plan", 1),
            page(IDEAS, "Ideas", ideas_edited_at),
        ]},
        {"view_id": "s2", "name": "Other", "is_space": true, "layout": 0, "children": [
            page(ELSEWHERE, elsewhere, 1),
        ]},
    ]}));
    server
        .mock_async(move |when, then| {
            when.method(GET).path("/api/workspace/ws/folder");
            then.status(200).json_body(tree);
        })
        .await
}

async fn serve_page<'a>(server: &'a MockServer, id: &str, content: &[Block]) -> Mock<'a> {
    let path = format!("/api/workspace/ws/page-view/{id}");
    let body = page_view(content);
    server
        .mock_async(move |when, then| {
            when.method(GET).path(path);
            then.status(200).json_body(body);
        })
        .await
}

async fn export(server: &MockServer, path: &str, output: &Path) -> ExportSummary {
    cmd_export(
        &ctx(server).await,
        "ws",
        Some(path),
        output.to_str().unwrap(),
    )
    .await
    .unwrap()
}

fn callouts(summary: &ExportSummary) -> Vec<(&str, usize)> {
    let mut found: Vec<_> = summary
        .losses
        .iter()
        .map(|file| (file.file.as_str(), file.losses.count("callout")))
        .collect();
    found.sort_unstable();
    found
}

#[tokio::test]
async fn a_folder_export_counts_the_losses_of_every_file() {
    let server = MockServer::start_async().await;
    serve_folder(&server, 1).await;
    serve_page(&server, PLAN, &[Callout("one"), Callout("two")]).await;
    serve_page(&server, IDEAS, &[Paragraph("plain")]).await;
    let dir = tempfile::tempdir().unwrap();

    let summary = export(&server, "Work", &dir.path().join("out")).await;

    let plan = dir
        .path()
        .join("out")
        .join("Work")
        .join("Plan.md")
        .display()
        .to_string();
    assert_eq!(callouts(&summary), [(plan.as_str(), 2)]);
    let json = summary.to_json();
    assert_eq!(json["written"], 2);
    assert_eq!(json["losses"]["total"]["callout"], 2);
    assert_eq!(
        json["losses"]["files"],
        json!([{"path": plan, "counts": {"callout": 2}}])
    );
    let note = summary.loss_note().unwrap();
    assert!(note.contains("will not bring back: 2 "), "{note}");
    assert!(note.contains("(in 1 of 2 pages written)"), "{note}");
    assert!(!note.contains("Unchanged"), "{note}");
    assert!(!note.contains('\n'), "{note}");
}

#[tokio::test]
async fn a_single_page_export_counts_its_losses() {
    let server = MockServer::start_async().await;
    serve_folder(&server, 1).await;
    serve_page(&server, PLAN, &[Callout("one"), Paragraph("plain")]).await;
    let dir = tempfile::tempdir().unwrap();

    let summary = export(&server, "Work/Plan", &dir.path().join("plan.md")).await;

    let plan = dir.path().join("plan.md").display().to_string();
    assert_eq!(callouts(&summary), [(plan.as_str(), 1)]);
    assert_eq!(summary.to_json()["losses"]["total"]["callout"], 1);
    let note = summary.loss_note().unwrap();
    assert!(
        note.contains("will not bring back: 1 callout. Keep"),
        "{note}"
    );
}

#[tokio::test]
async fn an_export_that_lost_nothing_has_empty_losses_and_no_note() {
    let server = MockServer::start_async().await;
    serve_folder(&server, 1).await;
    serve_page(&server, PLAN, &[Paragraph("plain")]).await;
    serve_page(&server, IDEAS, &[Paragraph("plain")]).await;
    let dir = tempfile::tempdir().unwrap();

    let tree = export(&server, "Work", &dir.path().join("out")).await;
    let page = export(&server, "Work/Plan", &dir.path().join("plan.md")).await;

    for summary in [tree, page] {
        assert_eq!(
            summary.to_json()["losses"],
            json!({"total": {}, "files": []})
        );
        assert_eq!(summary.loss_note(), None);
    }
}

#[tokio::test]
async fn a_second_export_counts_only_the_pages_it_wrote() {
    let server = MockServer::start_async().await;
    let first_folder = serve_folder(&server, 1).await;
    serve_page(&server, PLAN, &[Callout("one"), Callout("two")]).await;
    let first_ideas = serve_page(&server, IDEAS, &[Callout("three")]).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    export(&server, "Work", &out).await;
    first_folder.delete_async().await;
    first_ideas.delete_async().await;
    serve_page(&server, IDEAS, &[Callout("four")]).await;
    serve_folder(&server, 2).await;

    let summary = export(&server, "Work", &out).await;

    let ideas = out.join("Work").join("Ideas.md").display().to_string();
    assert_eq!(summary.unchanged, 1);
    assert_eq!(callouts(&summary), [(ideas.as_str(), 1)]);
    let note = summary.loss_note().unwrap();
    assert!(note.contains("(in 1 of 1 page written)"), "{note}");
    assert!(
        note.ends_with(" Unchanged pages are not counted (1)."),
        "{note}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_page_that_could_not_be_written_does_not_count() {
    use std::os::unix::fs::PermissionsExt as _;
    let server = MockServer::start_async().await;
    let first_folder = serve_folder(&server, 1).await;
    serve_page(&server, PLAN, &[Paragraph("plain")]).await;
    let first_ideas = serve_page(&server, IDEAS, &[Callout("three")]).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    export(&server, "Work", &out).await;
    let folder = out.join("Work");
    let allow = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode));
    allow(0o555).unwrap();
    first_folder.delete_async().await;
    first_ideas.delete_async().await;
    serve_page(&server, IDEAS, &[Callout("four")]).await;
    serve_folder(&server, 2).await;

    let summary = export(&server, "Work", &out).await;
    allow(0o755).unwrap();

    assert_eq!(summary.failed.len(), 1, "{summary:?}");
    assert_eq!(summary.failed_pages, 1);
    assert_eq!(callouts(&summary), []);
    assert_eq!(summary.loss_note(), None);
}

#[tokio::test]
async fn a_mention_shows_the_name_of_a_page_outside_the_exported_part() {
    let server = MockServer::start_async().await;
    let folder = serve_folder(&server, 1).await;
    serve_page(
        &server,
        PLAN,
        &[PageMention(ELSEWHERE), PageMention(DELETED)],
    )
    .await;
    serve_page(&server, IDEAS, &[PageMention(PLAN)]).await;
    let dir = tempfile::tempdir().unwrap();

    export(&server, "Work", &dir.path().join("out")).await;
    folder.assert_calls_async(1).await;
    export(&server, "Work/Plan", &dir.path().join("plan.md")).await;
    folder.assert_calls_async(2).await;

    for file in ["out/Work/Plan.md", "plan.md"] {
        let text = std::fs::read_to_string(dir.path().join(file)).unwrap();
        assert!(
            text.contains(&format!("[Page elsewhere]({ELSEWHERE})")),
            "{text}"
        );
        assert!(text.contains(&format!("[Page]({DELETED})")), "{text}");
    }
    let ideas = std::fs::read_to_string(dir.path().join("out/Work/Ideas.md")).unwrap();
    assert!(ideas.contains(&format!("[Plan]({PLAN})")), "{ideas}");
}

#[tokio::test]
async fn a_page_that_mentions_a_renamed_page_is_written_again() {
    let server = MockServer::start_async().await;
    let folder = serve_folder(&server, 1).await;
    serve_page(&server, PLAN, &[PageMention(ELSEWHERE)]).await;
    serve_page(&server, IDEAS, &[Paragraph("plain")]).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    export(&server, "Work", &out).await;
    folder.delete_async().await;
    serve_folder_with(&server, 1, "New name").await;

    let summary = export(&server, "Work", &out).await;

    assert_eq!(
        (summary.written.len(), summary.unchanged),
        (1, 1),
        "{summary:?}"
    );
    let plan = std::fs::read_to_string(out.join("Work/Plan.md")).unwrap();
    assert!(plan.contains(&format!("[New name]({ELSEWHERE})")), "{plan}");
}

#[test]
fn the_help_of_export_says_what_an_import_does_not_bring_back() {
    let mut commands = Cmd::augment_subcommands(clap::Command::new("appf"));
    let export = commands.find_subcommand_mut("export").unwrap();
    for help in [
        export.render_help().to_string(),
        export.render_long_help().to_string(),
    ] {
        for part in [
            "toggles, callouts and columns",
            "mentions of a sub-page or a database row",
            "colours",
            "first row becomes the header",
            "Databases of every kind and chats",
        ] {
            assert!(help.contains(part), "{part} is missing in: {help}");
        }
    }
}
