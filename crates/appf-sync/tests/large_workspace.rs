use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use appf_core::AppFlowyClient;
use appf_sync::export::export_views_to_directory_stats;
use appf_sync::importer::MarkdownImporter;
use appf_sync::progress::Progress;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use yrs::{Array, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

const PARENT: &str = "11111111-2222-3333-4444-555555555555";

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn peak_memory_kb() -> usize {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("VmHWM:"))
                .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
        })
        .unwrap_or(0)
}

fn page_update(paragraphs: usize) -> Vec<u8> {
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
    let meta = document.insert(&mut txn, "meta", MapPrelim::default());
    let children = meta.insert(&mut txn, "children_map", MapPrelim::default());
    let root_children = children.insert(&mut txn, "c_root", ArrayPrelim::default());
    let text_map = meta.insert(&mut txn, "text_map", MapPrelim::default());
    for index in 0..paragraphs {
        let id = format!("b{index}");
        let block = blocks.insert(&mut txn, id.as_str(), MapPrelim::default());
        block.insert(&mut txn, "ty", "paragraph");
        block.insert(&mut txn, "data", "{}");
        block.insert(&mut txn, "children", format!("c_{id}"));
        block.insert(&mut txn, "external_id", format!("t_{id}"));
        root_children.push_back(&mut txn, id.as_str());
        children.insert(&mut txn, format!("c_{id}"), ArrayPrelim::default());
        let text = format!(
            "Paragraph {index} of a made-up page. {}",
            "word ".repeat(20)
        );
        text_map.insert(&mut txn, format!("t_{id}"), TextPrelim::new(text));
    }
    drop(txn);
    let update = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    update
}

fn http_response(body: &Value) -> Arc<Vec<u8>> {
    let body = body.to_string();
    Arc::new(
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes(),
    )
}

struct Responses {
    page: Arc<Vec<u8>>,
    created: Arc<Vec<u8>>,
    folder: Arc<Vec<u8>>,
    uploaded: Arc<Vec<u8>>,
}

struct LocalServer {
    base_url: String,
    requests: Arc<AtomicUsize>,
    most_at_once: Arc<AtomicUsize>,
}

async fn serve(mut stream: TcpStream, responses: Arc<Responses>, server: Arc<Counters>) {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let head_end = loop {
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
        };
        let head = String::from_utf8_lossy(&buffer[..head_end]).to_lowercase();
        let body_length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(0);
        let request_line = head.lines().next().unwrap_or_default().to_string();
        while buffer.len() < head_end + body_length {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
        }
        buffer.drain(..head_end + body_length);

        server.requests.fetch_add(1, Ordering::SeqCst);
        let now = server.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        server.most_at_once.fetch_max(now, Ordering::SeqCst);
        tokio::time::sleep(server.latency).await;
        server.in_flight.fetch_sub(1, Ordering::SeqCst);

        let response = if request_line.starts_with("put ") {
            &responses.uploaded
        } else if request_line.starts_with("post ") {
            &responses.created
        } else if request_line.contains("/folder") {
            &responses.folder
        } else {
            &responses.page
        };
        if stream.write_all(response).await.is_err() {
            return;
        }
    }
}

struct Counters {
    requests: Arc<AtomicUsize>,
    most_at_once: Arc<AtomicUsize>,
    in_flight: AtomicUsize,
    latency: Duration,
}

async fn local_server(paragraphs: usize, latency: Duration) -> LocalServer {
    let bytes: Vec<u64> = page_update(paragraphs)
        .iter()
        .map(|b| u64::from(*b))
        .collect();
    let responses = Arc::new(Responses {
        page: http_response(&json!({"code": 0, "data": {"data": {"encoded_collab": bytes}}})),
        created: http_response(&json!({"code": 0, "data": {"view_id": "x"}})),
        folder: http_response(&json!({"code": 0, "data": {"children": []}})),
        uploaded: http_response(&json!({"code": 0, "data": {"file_id": "f1"}})),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let most_at_once = Arc::new(AtomicUsize::new(0));
    let counters = Arc::new(Counters {
        requests: Arc::clone(&requests),
        most_at_once: Arc::clone(&most_at_once),
        in_flight: AtomicUsize::new(0),
        latency,
    });
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ = stream.set_nodelay(true);
            tokio::spawn(serve(stream, Arc::clone(&responses), Arc::clone(&counters)));
        }
    });
    LocalServer {
        base_url,
        requests,
        most_at_once,
    }
}

async fn client(server: &LocalServer) -> AppFlowyClient {
    let client = AppFlowyClient::new(None, None, server.base_url.clone());
    client.set_access_token(Some("token".into())).await;
    client
}

fn made_up_views(pages: usize) -> Vec<Value> {
    let page = |number: usize| {
        json!({
            "view_id": format!("00000000-0000-4000-8000-{number:012x}"),
            "name": format!("Page {number}"),
            "layout": 0,
            "last_edited_time": "1",
            "children": [],
        })
    };
    let per_folder = 20;
    let folders: Vec<Value> = (0..pages)
        .step_by(per_folder)
        .map(|first| {
            let mut folder = page(first);
            folder["children"] = Value::Array(
                (first + 1..(first + per_folder).min(pages))
                    .map(page)
                    .collect(),
            );
            folder
        })
        .collect();
    folders
        .chunks(10)
        .enumerate()
        .map(|(index, chunk)| {
            json!({
                "view_id": format!("space-{index}"),
                "name": format!("Space {index}"),
                "is_space": true,
                "layout": 0,
                "children": chunk,
            })
        })
        .collect()
}

fn made_up_markdown_folder(root: &Path, pages: usize, paragraphs: usize) {
    let per_folder = 100;
    std::fs::write(root.join("shared.png"), vec![7u8; 20_000]).unwrap();
    for number in 0..pages {
        let folder = root.join(format!("Folder {:03}", number / per_folder));
        std::fs::create_dir_all(&folder).unwrap();
        let mut text = format!("# Page {number}\n\n");
        for index in 0..paragraphs {
            text.push_str(&format!(
                "Paragraph {index} with **bold** and a [link](https://example.com). {}\n\n",
                "word ".repeat(20)
            ));
        }
        if number % 50 == 0 {
            text.push_str("![shared](../shared.png)\n");
        }
        std::fs::write(folder.join(format!("Page {number:04}.md")), text).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "timing run: tools/cargo test --release -p appf-sync --test large_workspace -- --ignored --nocapture"]
async fn time_an_export_of_a_large_made_up_workspace() {
    let pages = setting("APPF_TIMING_PAGES", 1000);
    let paragraphs = setting("APPF_TIMING_PARAGRAPHS", 40);
    let latency = Duration::from_millis(setting("APPF_TIMING_LATENCY_MS", 20) as u64);
    let server = local_server(paragraphs, latency).await;
    let client = client(&server).await;
    let views = made_up_views(pages);
    let dir = tempfile::tempdir().unwrap();

    for run in ["first", "unchanged"] {
        let before = server.requests.load(Ordering::SeqCst);
        let mut written = Vec::new();
        let mut warnings = Vec::new();
        let mut unchanged = 0usize;
        let started = Instant::now();
        export_views_to_directory_stats(
            &client,
            "ws",
            &views,
            dir.path(),
            &mut written,
            &mut warnings,
            Some(&mut unchanged),
            &Progress::inactive(),
        )
        .await
        .unwrap();
        println!(
            "export ({run}): {pages} pages in {:?}; {} written, {unchanged} unchanged, {} warnings, {} requests, at most {} at once, peak memory {} kB",
            started.elapsed(),
            written.len(),
            warnings.len(),
            server.requests.load(Ordering::SeqCst) - before,
            server.most_at_once.load(Ordering::SeqCst),
            peak_memory_kb(),
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(written.len() + unchanged, pages);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "timing run: tools/cargo test --release -p appf-sync --test large_workspace -- --ignored --nocapture"]
async fn time_an_import_of_a_large_made_up_folder() {
    let pages = setting("APPF_TIMING_PAGES", 1000);
    let paragraphs = setting("APPF_TIMING_PARAGRAPHS", 40);
    let latency = Duration::from_millis(setting("APPF_TIMING_LATENCY_MS", 20) as u64);
    let server = local_server(paragraphs, latency).await;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Notes");
    std::fs::create_dir_all(&root).unwrap();
    made_up_markdown_folder(&root, pages, paragraphs);

    let mut importer = MarkdownImporter::new(client(&server).await, "ws");
    let started = Instant::now();
    let summary = importer
        .import_directory(root.to_str().unwrap(), PARENT, true)
        .await
        .unwrap();
    println!(
        "import: {} pages and {} images in {:?}; {} warnings, {} errors, {} requests, at most {} at once, peak memory {} kB",
        summary.created_page_count,
        summary.uploaded_asset_count,
        started.elapsed(),
        summary.warning_count,
        summary.error_count,
        server.requests.load(Ordering::SeqCst),
        server.most_at_once.load(Ordering::SeqCst),
        peak_memory_kb(),
    );
    assert_eq!(summary.error_count, 0, "{:?}", summary.errors);
    assert!(summary.created_page_count > pages);
}
