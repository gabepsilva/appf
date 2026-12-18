mod common;

use std::path::Path;

use appf_sync::server_import::{
    diagnostics_warnings, document_request, multipart_plan, new_children, page_name, pick_kind,
    read_document_status, read_zip_status, report_is_ready, DocumentFormat, DocumentProgress,
    ImportKind, UploadPart, ZipProgress, ZipSource,
};
use appf_sync::{cmd_import_document, cmd_import_zip};
use common::{counted_answers, ctx, ok};
use httpmock::prelude::*;
use serde_json::json;

const PARENT: &str = "a0000004-0000-4000-8000-000000000004";
const TASK: &str = "d0000001-0000-4000-8000-000000000001";
const PAGE: &str = "d0000002-0000-4000-8000-000000000002";
const OLD: &str = "d0000003-0000-4000-8000-000000000003";

fn file(folder: &Path, name: &str, content: &[u8]) -> String {
    let path = folder.join(name);
    std::fs::write(&path, content).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn the_file_extension_picks_the_import_and_a_zip_needs_from() {
    let folder = tempfile::tempdir().unwrap();
    let kind = |name: &str, from| pick_kind(Path::new(&file(folder.path(), name, b"x")), from);
    let document = |format| Some(ImportKind::Document(format));
    assert_eq!(kind("a.html", None).ok(), document(DocumentFormat::Html));
    assert_eq!(kind("a.HTM", None).ok(), document(DocumentFormat::Html));
    assert_eq!(kind("a.doc", None).ok(), document(DocumentFormat::Doc));
    assert_eq!(kind("a.docx", None).ok(), document(DocumentFormat::Docx));
    assert_eq!(kind("a.Pdf", None).ok(), document(DocumentFormat::Pdf));
    assert_eq!(kind("a.csv", None).ok(), Some(ImportKind::Csv));
    assert_eq!(kind("a.md", None).ok(), Some(ImportKind::Markdown));
    assert_eq!(
        kind("a.zip", Some(ZipSource::Notion)).ok(),
        Some(ImportKind::Zip(ZipSource::Notion))
    );
    let error = kind("b.zip", None).unwrap_err().to_string();
    assert!(
        error.contains("--from notion or --from confluence"),
        "{error}"
    );
    let error = kind("c.pdf", Some(ZipSource::Confluence))
        .unwrap_err()
        .to_string();
    assert!(error.contains("not a .zip file"), "{error}");
    assert_eq!(
        pick_kind(&folder.path().join("missing.pdf"), None).ok(),
        Some(ImportKind::Markdown)
    );
}

#[test]
fn the_document_request_names_the_file_and_gives_its_md5() {
    let request = document_request(b"abc", "Plan.docx", DocumentFormat::Docx, PARENT, None);
    assert_eq!(
        request,
        json!({"content_length": 3, "md5_base64": "kAFQmDzST7DWlj99KOF/cg==",
               "file_name": "Plan.docx", "format": "docx", "parent_view_id": PARENT})
    );
    let named = document_request(b"", "a.pdf", DocumentFormat::Pdf, PARENT, Some("Report"));
    assert_eq!(named["name"], "Report");
    assert_eq!(page_name(Path::new("dir/Plan.v2.docx"), None), "Plan.v2");
    assert_eq!(page_name(Path::new("Plan.docx"), Some("Other")), "Other");
}

#[test]
fn a_document_status_waits_finishes_with_warnings_or_fails_with_the_reason() {
    assert!(matches!(
        read_document_status(&json!({"status": "Processing"})).unwrap(),
        DocumentProgress::Waiting
    ));
    let done = json!({"status": "Completed", "view_id": PAGE, "diagnostics": {"warnings": [
        {"code": "pdf_images_not_imported", "count": 3, "message": "Images were skipped"}
    ]}});
    let DocumentProgress::Done { view_id, warnings } = read_document_status(&done).unwrap() else {
        panic!("not done");
    };
    assert_eq!(view_id, PAGE);
    assert_eq!(warnings, ["Images were skipped (3 times)"]);
    let failed = json!({"status": "Failed", "error": "not a valid .docx file"});
    let error = read_document_status(&failed).err().unwrap().to_string();
    assert!(error.contains("not a valid .docx file"), "{error}");
    assert!(read_document_status(&json!({"status": "Cancel"})).is_err());
}

#[test]
fn warnings_the_server_left_out_are_counted() {
    let status = json!({"diagnostics": {"warnings": [{"code": "x", "count": 1}],
                                        "omitted_warning_count": 4}});
    assert_eq!(
        diagnostics_warnings(&status),
        ["x", "4 more warnings were not listed by the server"]
    );
}

#[test]
fn a_large_upload_is_cut_into_the_parts_the_server_asks_for() {
    let multipart = json!({"part_presigned_urls": [
        {"part_number": 1, "presigned_url": "https://s/1"},
        {"part_number": 2, "presigned_url": "https://s/2"},
        {"part_number": 3, "presigned_url": "https://s/3"}
    ]});
    let part = |number, start, end| UploadPart {
        number,
        url: format!("https://s/{number}"),
        start,
        end,
    };
    assert_eq!(
        multipart_plan(&multipart, 10).unwrap(),
        [part(1, 0, 4), part(2, 4, 8), part(3, 8, 10)]
    );
    assert!(multipart_plan(&json!({"part_presigned_urls": []}), 10).is_err());
}

#[test]
fn a_zip_task_waits_until_the_server_lists_it_as_done_or_failed() {
    let tasks = |status| {
        json!({"tasks": [{"task_id": TASK, "status": status,
        "import_report": {"imported_collabs": 2}}]})
    };
    let source = ZipSource::Notion;
    assert!(matches!(
        read_zip_status(&json!({"tasks": []}), TASK, source).unwrap(),
        ZipProgress::Waiting
    ));
    for waiting in [0, 5] {
        assert!(matches!(
            read_zip_status(&tasks(waiting), TASK, source).unwrap(),
            ZipProgress::Waiting
        ));
    }
    let ZipProgress::Done(report) = read_zip_status(&tasks(1), TASK, source).unwrap() else {
        panic!("not done");
    };
    assert_eq!(report["imported_collabs"], 2);
    assert!(matches!(
        read_zip_status(&tasks(2), TASK, source).unwrap(),
        ZipProgress::FailedAfterImporting
    ));
    let nothing_imported = json!({"tasks": [{"task_id": TASK, "status": 2,
        "import_report": {"imported_collabs": 0, "total_collabs": 0}}]});
    assert!(read_zip_status(&nothing_imported, TASK, source).is_err());
    let no_report = json!({"tasks": [{"task_id": TASK, "status": 2}]});
    assert!(read_zip_status(&no_report, TASK, source).is_err());
    for failed in [3, 4] {
        let error = read_zip_status(&tasks(failed), TASK, source)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("Notion export"), "{error}");
    }
}

#[test]
fn the_new_pages_are_the_children_that_were_not_there_before() {
    let before = [json!({"view_id": OLD, "name": "Old"})];
    let after = [
        json!({"view_id": OLD, "name": "Old"}),
        json!({"view_id": PAGE, "name": "Trip"}),
    ];
    assert_eq!(
        new_children(&before, &after),
        [(PAGE.to_string(), "Trip".to_string())]
    );
}

fn parent_lookup(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/api/workspace/ws/folder")
            .query_param_missing("root_view_id");
        then.status(200).json_body(ok(json!({
            "view_id": "ws", "name": "Workspace", "layout": 0, "children": [
                {"view_id": PARENT, "name": "General", "is_space": true, "layout": 0, "children": []}
            ]
        })));
    });
}

#[tokio::test]
async fn a_word_file_is_uploaded_and_the_new_page_is_given() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let upload = server.url("/storage/doc");
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/api/import/ws/document")
            .json_body_includes(
                json!({"file_name": "Plan.docx", "format": "docx", "parent_view_id": PARENT})
                    .to_string(),
            );
        then.status(200)
            .json_body(ok(json!({"task_id": TASK, "presigned_url": upload})));
    });
    let put = server.mock(|when, then| {
        when.method(PUT)
            .path("/storage/doc")
            .header(
                "content-type",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            )
            .body("word bytes");
        then.status(200);
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/api/import/ws/document/{TASK}"));
        then.status(200).json_body(ok(json!({
            "task_id": TASK, "status": "Completed", "view_id": PAGE
        })));
    });
    let folder = tempfile::tempdir().unwrap();
    let local = file(folder.path(), "Plan.docx", b"word bytes");
    let c = ctx(&server).await;
    let done = cmd_import_document(&c, "ws", "General", &local, false, None)
        .await
        .unwrap();
    create.assert();
    put.assert();
    assert_eq!((done.view_id.as_str(), done.name.as_str()), (PAGE, "Plan"));
}

#[tokio::test]
async fn a_document_import_that_cannot_upload_is_cancelled_on_the_server() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let upload = server.url("/storage/doc");
    server.mock(|when, then| {
        when.method(POST).path("/api/import/ws/document");
        then.status(200)
            .json_body(ok(json!({"task_id": TASK, "presigned_url": upload})));
    });
    server.mock(|when, then| {
        when.method(PUT).path("/storage/doc");
        then.status(403).body("<Error>AccessDenied</Error>");
    });
    let cancel = server.mock(|when, then| {
        when.method(POST)
            .path(format!("/api/import/tasks/{TASK}/cancel"));
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok"}));
    });
    let folder = tempfile::tempdir().unwrap();
    let local = file(folder.path(), "page.html", b"<p>hi</p>");
    let c = ctx(&server).await;
    let error = cmd_import_document(&c, "ws", "General", &local, false, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("403"), "{error}");
    cancel.assert();
}

#[tokio::test]
async fn a_large_notion_export_goes_up_in_parts_and_its_report_is_given() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path("/api/workspace/ws/folder")
            .query_param("root_view_id", PARENT);
        then.status(200)
            .json_body(ok(json!({"view_id": PARENT, "children": [
                {"view_id": OLD, "name": "Old"}
            ]})));
    });
    let create = server.mock(|when, then| {
        when.method(POST)
            .path("/api/import/ws/notion")
            .query_param("page_id", PARENT)
            .json_body(json!({"content_length": 5, "md5_base64": "XUFAKrxLKna5cZ2REBfFkg=="}));
        then.status(200).json_body(ok(json!({
            "task_id": TASK, "presigned_url": "",
            "multipart": {"upload_id": "up", "s3_key": "key", "part_presigned_urls": [
                {"part_number": 1, "presigned_url": server.url("/storage/part1")},
                {"part_number": 2, "presigned_url": server.url("/storage/part2")}
            ]}
        })));
    });
    let first = server.mock(|when, then| {
        when.method(PUT)
            .path("/storage/part1")
            .header("content-type", "application/zip")
            .body("hel");
        then.status(200).header("ETag", "\"tag1\"");
    });
    let second = server.mock(|when, then| {
        when.method(PUT).path("/storage/part2").body("lo");
        then.status(200).header("ETag", "\"tag2\"");
    });
    let complete = server.mock(|when, then| {
        when.method(POST)
            .path("/api/import/complete-multipart")
            .json_body(json!({"s3_key": "key", "upload_id": "up", "parts": [
                {"e_tag": "tag1", "part_number": 1}, {"e_tag": "tag2", "part_number": 2}
            ]}));
        then.status(200)
            .json_body(json!({"code": 0, "message": "ok"}));
    });
    let listed = server.mock(|when, then| {
        when.method(GET).path("/api/import");
        then.status(200)
            .json_body(ok(json!({"tasks": [{"task_id": TASK, "status": 1,
            "import_report": {"imported_collabs": 2, "total_collabs": 2,
                              "failed_collabs": 0, "skipped_collabs": 0}}]})));
    });
    let folder = tempfile::tempdir().unwrap();
    let local = file(folder.path(), "export.zip", b"hello");
    let c = ctx(&server).await;
    let import = cmd_import_zip(&c, "ws", "General", &local, ZipSource::Notion, false, None);
    let done = import.await.unwrap();
    create.assert();
    first.assert();
    second.assert();
    complete.assert();
    listed.assert();
    assert_eq!(done.report["imported_collabs"], 2);
    assert!(done.pages.is_empty());
}

#[tokio::test]
async fn options_that_do_not_fit_an_export_are_refused_before_any_request() {
    let server = MockServer::start_async().await;
    let any = server.mock(|when, then| {
        when.any_request();
        then.status(500);
    });
    let folder = tempfile::tempdir().unwrap();
    let zip = file(folder.path(), "export.zip", b"PK");
    let pdf = file(folder.path(), "a.pdf", b"%PDF");
    let c = ctx(&server).await;
    let source = ZipSource::Confluence;
    assert!(
        cmd_import_zip(&c, "ws", "General", &zip, source, false, Some("T"))
            .await
            .is_err()
    );
    assert!(
        cmd_import_zip(&c, "ws", "General", &zip, source, true, None)
            .await
            .is_err()
    );
    assert!(cmd_import_zip(&c, "ws", "/", &zip, source, false, None)
        .await
        .is_err());
    assert!(cmd_import_document(&c, "ws", "General", &pdf, true, None)
        .await
        .is_err());
    assert_eq!(any.calls(), 0);
}

#[test]
fn a_report_without_counts_or_with_no_items_for_new_pages_is_not_ready() {
    let full = json!({"imported_collabs": 2, "total_collabs": 2});
    let empty = json!({"imported_collabs": 0, "total_collabs": 0});
    assert!(report_is_ready(&full, true));
    assert!(report_is_ready(&empty, false));
    assert!(!report_is_ready(&empty, true));
    assert!(!report_is_ready(&json!(null), false));
    assert!(!report_is_ready(&json!({}), true));
}

#[tokio::test]
async fn a_report_the_server_fills_in_after_the_task_is_done_is_waited_for() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let children = server.mock(|when, then| {
        when.method(GET)
            .path("/api/workspace/ws/folder")
            .query_param("root_view_id", PARENT);
        then.respond_with(counted_answers(vec![
            json!({"view_id": PARENT, "children": []}),
            json!({"view_id": PARENT, "children": [{"view_id": PAGE, "name": "Release notes"}]}),
        ]));
    });
    server.mock(|when, then| {
        when.method(POST).path("/api/import/ws/confluence");
        then.status(200).json_body(ok(json!({
            "task_id": TASK, "presigned_url": server.url("/storage/zip")
        })));
    });
    server.mock(|when, then| {
        when.method(PUT).path("/storage/zip");
        then.status(200);
    });
    let listed = server.mock(|when, then| {
        when.method(GET).path("/api/import");
        then.respond_with(counted_answers(vec![
            json!({"tasks": [{"task_id": TASK, "status": 1, "import_report": null}]}),
            json!({"tasks": [{"task_id": TASK, "status": 1, "import_report": {
                "imported_collabs": 2, "total_collabs": 2, "failed_collabs": 0, "skipped_collabs": 0
            }}]}),
        ]));
    });
    let folder = tempfile::tempdir().unwrap();
    let local = file(folder.path(), "confluence.zip", b"zip bytes");
    let c = ctx(&server).await;
    let done = cmd_import_zip(
        &c,
        "ws",
        "General",
        &local,
        ZipSource::Confluence,
        false,
        None,
    )
    .await
    .unwrap();
    assert_eq!(children.calls(), 2);
    assert_eq!(listed.calls(), 2);
    assert_eq!(
        done.pages,
        [(PAGE.to_string(), "Release notes".to_string())]
    );
    assert_eq!(done.report["total_collabs"], 2);
    assert_eq!(done.report["imported_collabs"], 2);
}

#[tokio::test]
async fn a_failed_read_while_waiting_for_the_report_keeps_the_finished_import() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path("/api/workspace/ws/folder")
            .query_param("root_view_id", PARENT);
        then.respond_with(counted_answers(vec![
            json!({"view_id": PARENT, "children": []}),
            json!({"view_id": PARENT, "children": [{"view_id": PAGE, "name": "Wiki"}]}),
        ]));
    });
    server.mock(|when, then| {
        when.method(POST).path("/api/import/ws/notion");
        then.status(200).json_body(ok(json!({
            "task_id": TASK, "presigned_url": server.url("/storage/zip")
        })));
    });
    server.mock(|when, then| {
        when.method(PUT).path("/storage/zip");
        then.status(200);
    });
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let listed = server.mock(|when, then| {
        when.method(GET).path("/api/import");
        then.respond_with(move |_: &httpmock::HttpMockRequest| {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                httpmock::HttpMockResponse::builder()
                    .status(200)
                    .header("content-type", "application/json")
                    .body(
                        ok(json!({"tasks": [{"task_id": TASK, "status": 1, "import_report": null}]}))
                            .to_string(),
                    )
                    .build()
            } else {
                httpmock::HttpMockResponse::builder()
                    .status(404)
                    .header("content-type", "application/json")
                    .body(json!({"code": 1, "message": "gone"}).to_string())
                    .build()
            }
        });
    });
    let folder = tempfile::tempdir().unwrap();
    let local = file(folder.path(), "notion.zip", b"zip bytes");
    let c = ctx(&server).await;
    let done = cmd_import_zip(&c, "ws", "General", &local, ZipSource::Notion, false, None)
        .await
        .unwrap();
    assert_eq!(listed.calls(), 2);
    assert_eq!(done.pages, [(PAGE.to_string(), "Wiki".to_string())]);
    assert!(done.report.is_null());
}

const SECOND_TASK: &str = "d0000004-0000-4000-8000-000000000004";

fn imported_then_undone() -> serde_json::Value {
    json!({"imported_collabs": 2, "total_collabs": 2, "failed_collabs": 0, "skipped_collabs": 0})
}

fn confluence_tasks<'a>(server: &'a MockServer, tasks: &[&str]) -> httpmock::Mock<'a> {
    let upload = server.url("/storage/zip");
    let answers = tasks
        .iter()
        .map(|task| json!({"task_id": task, "presigned_url": upload}))
        .collect();
    server.mock(|when, then| {
        when.method(PUT).path("/storage/zip");
        then.status(200);
    });
    server.mock(|when, then| {
        when.method(POST).path("/api/import/ws/confluence");
        then.respond_with(counted_answers(answers));
    })
}

fn children_of_the_parent(server: &MockServer, answers: Vec<serde_json::Value>) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/api/workspace/ws/folder")
            .query_param("root_view_id", PARENT);
        then.respond_with(counted_answers(answers));
    });
}

fn listed_tasks(server: &MockServer, tasks: serde_json::Value) {
    server.mock(|when, then| {
        when.method(GET).path("/api/import");
        then.status(200).json_body(ok(json!({ "tasks": tasks })));
    });
}

async fn import_confluence(
    server: &MockServer,
) -> appf_core::Result<appf_sync::server_import::ZipImport> {
    let folder = tempfile::tempdir().unwrap();
    let local = file(folder.path(), "confluence.zip", b"zip bytes");
    let c = ctx(server).await;
    cmd_import_zip(
        &c,
        "ws",
        "General",
        &local,
        ZipSource::Confluence,
        false,
        None,
    )
    .await
}

#[tokio::test]
async fn a_failed_export_import_that_left_no_page_is_tried_again_and_then_imported() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let create = confluence_tasks(&server, &[TASK, SECOND_TASK]);
    let none = json!({"view_id": PARENT, "children": []});
    let made = json!({"view_id": PARENT, "children": [{"view_id": PAGE, "name": "Release notes"}]});
    children_of_the_parent(&server, vec![none.clone(), none.clone(), none, made]);
    listed_tasks(
        &server,
        json!([
            {"task_id": TASK, "status": 2, "import_report": imported_then_undone()},
            {"task_id": SECOND_TASK, "status": 1, "import_report": {
                "imported_collabs": 2, "total_collabs": 2, "failed_collabs": 0, "skipped_collabs": 0}}
        ]),
    );
    let done = import_confluence(&server).await.unwrap();
    assert_eq!(create.calls(), 2);
    assert_eq!(done.task_id, SECOND_TASK);
    assert_eq!(
        done.pages,
        [(PAGE.to_string(), "Release notes".to_string())]
    );
}

#[tokio::test]
async fn a_failed_export_import_after_which_a_page_appeared_is_not_tried_again() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let create = confluence_tasks(&server, &[TASK, SECOND_TASK]);
    children_of_the_parent(
        &server,
        vec![
            json!({"view_id": PARENT, "children": []}),
            json!({"view_id": PARENT, "children": [{"view_id": PAGE, "name": "Release notes"}]}),
        ],
    );
    listed_tasks(
        &server,
        json!([{"task_id": TASK, "status": 2, "import_report": imported_then_undone()}]),
    );
    let error = import_confluence(&server).await.unwrap_err().to_string();
    assert_eq!(create.calls(), 1);
    assert!(error.contains(&format!("{PAGE}  Release notes")), "{error}");
    assert!(error.contains("appf did not try again"), "{error}");
    assert!(error.contains("--from confluence"), "{error}");
}

#[tokio::test]
async fn an_export_import_that_fails_every_time_stops_after_three_tries() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let create = confluence_tasks(&server, &[TASK]);
    children_of_the_parent(&server, vec![json!({"view_id": PARENT, "children": []})]);
    listed_tasks(
        &server,
        json!([{"task_id": TASK, "status": 2, "import_report": imported_then_undone()}]),
    );
    let error = import_confluence(&server).await.unwrap_err().to_string();
    assert_eq!(create.calls(), 3);
    assert!(error.contains("Confluence export in 3 tries"), "{error}");
    assert!(error.contains("--from confluence"), "{error}");
}

#[tokio::test]
async fn an_export_the_server_fails_before_it_imports_an_item_is_not_tried_again() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let create = confluence_tasks(&server, &[TASK, SECOND_TASK]);
    children_of_the_parent(&server, vec![json!({"view_id": PARENT, "children": []})]);
    listed_tasks(
        &server,
        json!([{"task_id": TASK, "status": 2, "import_report": {
            "imported_collabs": 0, "total_collabs": 0, "failed_collabs": 0, "skipped_collabs": 0}}]),
    );
    let error = import_confluence(&server).await.unwrap_err().to_string();
    assert_eq!(create.calls(), 1);
    assert!(error.contains("Confluence export: it failed."), "{error}");
}

#[tokio::test]
async fn a_page_of_a_failed_export_import_that_appears_during_the_wait_stops_the_next_try() {
    let server = MockServer::start_async().await;
    parent_lookup(&server);
    let create = confluence_tasks(&server, &[TASK, SECOND_TASK]);
    let none = json!({"view_id": PARENT, "children": []});
    let late = json!({"view_id": PARENT, "children": [{"view_id": PAGE, "name": "Release notes"}]});
    children_of_the_parent(&server, vec![none.clone(), none, late]);
    listed_tasks(
        &server,
        json!([
            {"task_id": TASK, "status": 2, "import_report": imported_then_undone()},
            {"task_id": SECOND_TASK, "status": 1, "import_report": imported_then_undone()}
        ]),
    );
    let error = import_confluence(&server).await.unwrap_err().to_string();
    assert_eq!(create.calls(), 1);
    assert!(error.contains(&format!("{PAGE}  Release notes")), "{error}");
    assert!(error.contains("appf did not try again"), "{error}");
}
