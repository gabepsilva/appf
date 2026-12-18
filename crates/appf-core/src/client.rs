use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use reqwest::{Method, Response, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{Mutex, RwLock};

use crate::error::{Error, Result};

pub const DEFAULT_BASE_URL: &str = "https://beta.appflowy.cloud";

const ROW_DETAIL_BATCH_SIZE: usize = 100;

const ROW_DETAIL_MAX_CONCURRENCY: usize = 4;

pub const MULTIPART_CHUNK_SIZE_BYTES: usize = 5 * 1024 * 1024;

const MULTIPART_MAX_CONCURRENCY: usize = 3;

const MULTIPART_MAX_PART_RETRIES: u32 = 3;

const MAX_RETRY_AFTER_SECS: f64 = 60.0;
const SERVER_BUSY: i64 = 1079;
const BUSY_SERVER_WAITS: [Duration; 3] = [
    Duration::from_millis(200),
    Duration::from_millis(500),
    Duration::from_millis(1000),
];

const RETRY_LATER: i64 = -5;
const RETRY_LATER_WAITS: [Duration; 4] = [
    Duration::from_millis(500),
    Duration::from_millis(1000),
    Duration::from_millis(2000),
    Duration::from_millis(4000),
];

fn is_server_busy(error: &Error) -> bool {
    matches!(
        error,
        Error::Api {
            code: Some(SERVER_BUSY),
            ..
        }
    )
}

fn is_asked_to_retry_later(error: &Error) -> bool {
    matches!(
        error,
        Error::Api {
            code: Some(RETRY_LATER),
            message,
            ..
        } if message.contains("retry later")
    )
}

const MEGABYTE: usize = 1024 * 1024;

pub const JSON_RESPONSE_LIMIT_BYTES: usize = 64 * MEGABYTE;

pub const RAW_RESPONSE_LIMIT_BYTES: usize = 256 * MEGABYTE;

pub const ANSWER_TOO_LARGE: &str = "The server sent more than";

const ERROR_ENVELOPE_LIMIT_BYTES: usize = MEGABYTE;

const PATH_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Debug, Clone, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: Option<i64>,
}

pub fn path_segment(id: &str) -> Result<String> {
    if matches!(id, "" | "." | "..") {
        return Err(Error::Validation(format!(
            "'{id}' cannot be used as an id in a request path."
        )));
    }
    Ok(encode_segment(id))
}

fn encode_segment(part: &str) -> String {
    utf8_percent_encode(part, PATH_ENCODE_SET).to_string()
}

fn origin(base_url: &str) -> Option<(String, String, Option<u16>)> {
    let url = reqwest::Url::parse(base_url.trim_end_matches('/')).ok()?;
    let host = url.host_str()?.to_string();
    Some((url.scheme().to_string(), host, url.port_or_known_default()))
}

pub fn same_server(left: &str, right: &str) -> bool {
    matches!((origin(left), origin(right)), (Some(left), Some(right)) if left == right)
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

pub fn check_base_url(base_url: &str, allow_http: bool) -> Result<()> {
    let Some((scheme, host, _)) = origin(base_url) else {
        return Err(Error::Validation(format!(
            "'{base_url}' is not a server address. Give a URL such as https://appflowy.example.com."
        )));
    };
    match scheme.as_str() {
        "https" => Ok(()),
        "http" if allow_http || is_loopback_host(&host) => Ok(()),
        "http" => Err(Error::Other(format!(
            "Refused to use {base_url}: over plain http:// the password and the session tokens \
             cross the network unencrypted. Use an https:// address, or pass --allow-http to \
             accept this."
        ))),
        _ => Err(Error::Validation(format!(
            "'{base_url}' is not a server address. It must start with https://."
        ))),
    }
}

pub fn check_upload_url(url: &str, allow_http: bool) -> Result<()> {
    let refused = |why: &str| {
        Err(Error::Other(format!(
            "The server gave an upload address that appf does not use: {why}. Nothing was uploaded."
        )))
    };
    match origin(url) {
        Some((scheme, _, _)) if scheme == "https" => Ok(()),
        Some((scheme, host, _)) if scheme == "http" => {
            if allow_http || is_loopback_host(&host) {
                Ok(())
            } else {
                refused("it is plain http:// on another machine; pass --allow-http to accept it")
            }
        }
        _ => refused("it is not an https:// address"),
    }
}

fn is_token_grant(path: &str) -> bool {
    path.starts_with("/gotrue/token")
}

fn response_too_large(limit: usize) -> Error {
    Error::Other(format!(
        "{ANSWER_TOO_LARGE} {} MB in one answer; appf stopped reading it.",
        limit / MEGABYTE
    ))
}

async fn read_body(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(response_too_large(limit));
    }
    let declared = response.content_length().unwrap_or(0) as usize;
    let mut body = Vec::with_capacity(declared);
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > limit {
            return Err(response_too_large(limit));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn content_type_of(response: &Response) -> Option<String> {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

fn raw_body_error(status: u16, content_type: Option<&str>, body: &[u8]) -> Option<Error> {
    let looks_json =
        content_type.is_some_and(|ct| ct.contains("json")) || body.first() == Some(&b'{');
    if looks_json {
        if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(body) {
            let code = map.get("code").and_then(Value::as_i64);
            if status >= 400 || code.is_some_and(|code| code != 0) {
                let message = api_error_message(&map, status);
                return Some(Error::api(message, Some(status), code));
            }
        }
    }
    if status >= 400 {
        let snippet: String = String::from_utf8_lossy(body)
            .trim()
            .chars()
            .take(200)
            .collect();
        return Some(Error::NonJsonBody {
            status,
            body_snippet: snippet,
        });
    }
    None
}

pub struct Download {
    pub bytes: u64,
    pub content_type: Option<String>,
}

pub struct RawResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub headers: reqwest::header::HeaderMap,
    pub body: Vec<u8>,
}

struct ClientInner {
    http: reqwest::Client,
    email: RwLock<Option<String>>,
    password: RwLock<Option<String>>,
    base_url: RwLock<String>,
    access_token: RwLock<Option<String>>,
    refresh_token: RwLock<Option<String>>,
    max_retries: u32,
    backoff_base: f64,
    reauth_lock: Mutex<()>,
    write_marks: AtomicU64,
    collab_versions: std::sync::Mutex<HashMap<String, String>>,
}

struct WriteInFlight<'a>(&'a AtomicU64);

impl<'a> WriteInFlight<'a> {
    fn begin(marks: &'a AtomicU64) -> Self {
        marks.fetch_add(1, Ordering::Relaxed);
        Self(marks)
    }
}

impl Drop for WriteInFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub struct AppFlowyClient {
    inner: Arc<ClientInner>,
}

enum BodyKind<'a> {
    Json(Option<Value>),
    Content {
        bytes: &'a [u8],
        content_type: &'a str,
    },
}

impl AppFlowyClient {
    pub fn new(
        email: Option<String>,
        password: Option<String>,
        base_url: impl Into<String>,
    ) -> Self {
        let email = email.filter(|e| !e.is_empty());
        let password = password.filter(|p| !p.is_empty());
        let base_url = base_url.into();
        Self {
            inner: Arc::new(ClientInner {
                http: reqwest::Client::builder()
                    .timeout(Duration::from_secs(60))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .expect("reqwest client builds with no custom config"),
                email: RwLock::new(email),
                password: RwLock::new(password),
                base_url: RwLock::new(base_url.trim_end_matches('/').to_string()),
                access_token: RwLock::new(None),
                refresh_token: RwLock::new(None),
                max_retries: 3,
                backoff_base: 0.5,
                reauth_lock: Mutex::new(()),
                write_marks: AtomicU64::new(0),
                collab_versions: std::sync::Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn write_marks(&self) -> u64 {
        self.inner.write_marks.load(Ordering::Relaxed)
    }

    pub fn remember_collab_version(&self, object_id: &str, version: Option<&str>) {
        if let Ok(mut versions) = self.inner.collab_versions.lock() {
            match version {
                Some(version) => versions.insert(object_id.to_string(), version.to_string()),
                None => versions.remove(object_id),
            };
        }
    }

    pub fn collab_version(&self, object_id: &str) -> Option<String> {
        self.inner
            .collab_versions
            .lock()
            .ok()
            .and_then(|versions| versions.get(object_id).cloned())
    }

    pub async fn email(&self) -> Option<String> {
        self.inner.email.read().await.clone()
    }

    pub async fn set_email(&self, email: Option<String>) {
        *self.inner.email.write().await = email.filter(|e| !e.is_empty());
    }

    pub async fn password(&self) -> Option<String> {
        self.inner.password.read().await.clone()
    }

    pub async fn set_password(&self, password: Option<String>) {
        *self.inner.password.write().await = password.filter(|p| !p.is_empty());
    }

    pub async fn base_url(&self) -> String {
        self.inner.base_url.read().await.clone()
    }

    pub async fn set_base_url(&self, base_url: impl Into<String>) {
        *self.inner.base_url.write().await = base_url.into().trim_end_matches('/').to_string();
    }

    pub async fn access_token(&self) -> Option<String> {
        self.inner.access_token.read().await.clone()
    }

    pub async fn set_access_token(&self, access_token: Option<String>) {
        *self.inner.access_token.write().await = access_token;
    }

    pub async fn refresh_token_value(&self) -> Option<String> {
        self.inner.refresh_token.read().await.clone()
    }

    pub async fn set_refresh_token(&self, refresh_token: Option<String>) {
        *self.inner.refresh_token.write().await = refresh_token;
    }

    async fn set_token_response(&self, token: &TokenResponse) {
        *self.inner.access_token.write().await = Some(token.access_token.clone());
        *self.inner.refresh_token.write().await = Some(token.refresh_token.clone());
    }

    pub async fn login(&self) -> Result<TokenResponse> {
        let (Some(email), Some(password)) = (self.email().await, self.password().await) else {
            return Err(Error::Validation(
                "Email and password are required for login.".into(),
            ));
        };
        let body = self
            .request_inner(
                Method::POST,
                "/gotrue/token?grant_type=password",
                None,
                Some(json!({ "email": email, "password": password })),
                false,
                &[],
            )
            .await?;
        let token: TokenResponse = serde_json::from_value(body)?;
        self.set_token_response(&token).await;
        Ok(token)
    }

    pub async fn sso_url(
        &self,
        domain: &str,
        redirect_to: &str,
        code_challenge: &str,
    ) -> Result<String> {
        let body = self
            .request_inner(
                Method::POST,
                "/gotrue/sso",
                None,
                Some(json!({
                    "domain": domain,
                    "redirect_to": redirect_to,
                    "code_challenge": code_challenge,
                    "code_challenge_method": "s256",
                    "skip_http_redirect": true,
                })),
                false,
                &[],
            )
            .await?;
        body.get("url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| Error::Other("The server gave no sign-in address.".into()))
    }

    pub async fn login_with_code(&self, code: &str, code_verifier: &str) -> Result<TokenResponse> {
        let body = self
            .request_inner(
                Method::POST,
                "/gotrue/token?grant_type=pkce",
                None,
                Some(json!({ "auth_code": code, "code_verifier": code_verifier })),
                false,
                &[],
            )
            .await?;
        if let Some(email) = body.pointer("/user/email").and_then(Value::as_str) {
            self.set_email(Some(email.to_string())).await;
        }
        let token: TokenResponse = serde_json::from_value(body)?;
        self.set_token_response(&token).await;
        Ok(token)
    }

    pub async fn refresh_token(&self) -> Result<TokenResponse> {
        let Some(refresh_token) = self.refresh_token_value().await else {
            return Err(Error::Validation(
                "No refresh token available. Please login first.".into(),
            ));
        };
        let body = self
            .request_inner(
                Method::POST,
                "/gotrue/token?grant_type=refresh_token",
                None,
                Some(json!({ "refresh_token": refresh_token })),
                false,
                &[],
            )
            .await?;
        let token: TokenResponse = serde_json::from_value(body)?;
        self.set_token_response(&token).await;
        Ok(token)
    }

    pub async fn refresh_token_locked(&self) -> Result<TokenResponse> {
        let _guard = self.inner.reauth_lock.lock().await;
        self.refresh_token().await
    }

    pub async fn login_locked(&self) -> Result<TokenResponse> {
        let _guard = self.inner.reauth_lock.lock().await;
        self.login().await
    }

    pub async fn refresh_token_with(&self, candidate: Option<String>) -> Result<TokenResponse> {
        let _guard = self.inner.reauth_lock.lock().await;
        match candidate.filter(|token| !token.is_empty()) {
            Some(candidate) => {
                let previous = self.refresh_token_value().await;
                self.set_refresh_token(Some(candidate)).await;
                match self.refresh_token().await {
                    Ok(token) => Ok(token),
                    Err(err) => {
                        self.set_refresh_token(previous).await;
                        Err(err)
                    }
                }
            }
            None => self.refresh_token().await,
        }
    }

    pub async fn get_database_fields(
        &self,
        workspace_id: &str,
        database_id: &str,
    ) -> Result<Value> {
        let (workspace_id, database_id) = (path_segment(workspace_id)?, path_segment(database_id)?);
        self.request(
            Method::GET,
            &format!("/api/workspace/{workspace_id}/database/{database_id}/fields"),
            None,
            None,
        )
        .await
    }

    pub async fn get_database_row_ids(
        &self,
        workspace_id: &str,
        database_id: &str,
    ) -> Result<Value> {
        let (workspace_id, database_id) = (path_segment(workspace_id)?, path_segment(database_id)?);
        self.request(
            Method::GET,
            &format!("/api/workspace/{workspace_id}/database/{database_id}/row"),
            None,
            None,
        )
        .await
    }

    pub async fn get_database_row_ids_updated(
        &self,
        workspace_id: &str,
        database_id: &str,
        after: Option<&str>,
    ) -> Result<Value> {
        let (workspace_id, database_id) = (path_segment(workspace_id)?, path_segment(database_id)?);
        let params: Vec<(&str, String)> = after
            .map(|after| vec![("after", after.to_string())])
            .unwrap_or_default();
        self.request(
            Method::GET,
            &format!("/api/workspace/{workspace_id}/database/{database_id}/row/updated"),
            Some(&params),
            None,
        )
        .await
    }

    pub async fn get_database_row_details(
        &self,
        workspace_id: &str,
        database_id: &str,
        row_ids: &[String],
        with_doc: Option<bool>,
    ) -> Result<Value> {
        use futures::StreamExt as _;

        if row_ids.is_empty() {
            return Err(Error::Validation("At least one row ID is required.".into()));
        }
        let (workspace_id, database_id) = (path_segment(workspace_id)?, path_segment(database_id)?);
        let path = format!("/api/workspace/{workspace_id}/database/{database_id}/row/detail");
        let path = &path;
        let mut batches = Vec::with_capacity(row_ids.len().div_ceil(ROW_DETAIL_BATCH_SIZE));
        for chunk in row_ids.chunks(ROW_DETAIL_BATCH_SIZE) {
            batches.push(async move {
                let mut params = vec![("ids", chunk.join(","))];
                if let Some(with_doc) = with_doc {
                    params.push(("with_doc", with_doc.to_string()));
                }
                self.request(Method::GET, path, Some(&params), None).await
            });
        }
        let mut answers = futures::stream::iter(batches).buffered(ROW_DETAIL_MAX_CONCURRENCY);
        let mut results = Vec::new();
        while let Some(body) = answers.next().await {
            match body? {
                Value::Array(items) => results.extend(items),
                other => results.push(other),
            }
        }
        Ok(Value::Array(results))
    }

    pub async fn create_database_row(
        &self,
        workspace_id: &str,
        database_id: &str,
        cells: Option<Value>,
        document: Option<String>,
    ) -> Result<Value> {
        let (workspace_id, database_id) = (path_segment(workspace_id)?, path_segment(database_id)?);
        self.request(
            Method::POST,
            &format!("/api/workspace/{workspace_id}/database/{database_id}/row"),
            None,
            Some(json!({
                "cells": cells.unwrap_or_else(|| json!({})),
                "document": document,
            })),
        )
        .await
    }

    pub async fn upsert_database_row(
        &self,
        workspace_id: &str,
        database_id: &str,
        pre_hash: &str,
        cells: Option<Value>,
        document: Option<String>,
    ) -> Result<Value> {
        let (workspace_id, database_id) = (path_segment(workspace_id)?, path_segment(database_id)?);
        self.request(
            Method::PUT,
            &format!("/api/workspace/{workspace_id}/database/{database_id}/row"),
            None,
            Some(json!({
                "pre_hash": pre_hash,
                "cells": cells.unwrap_or_else(|| json!({})),
                "document": document,
            })),
        )
        .await
    }

    pub async fn upload_file_blob_v1(
        &self,
        workspace_id: &str,
        parent_dir: &str,
        content: &[u8],
        content_type: &str,
    ) -> Result<Value> {
        let workspace = path_segment(workspace_id)?;
        let encoded_parent_dir = path_segment(parent_dir)?;
        let data = self
            .request_content_inner(
                Method::PUT,
                &format!("/api/file_storage/{workspace}/v1/blob/{encoded_parent_dir}"),
                content,
                content_type,
                true,
            )
            .await?;
        let mut data = match data {
            Value::Object(map) => map,
            _ => {
                return Err(Error::Other(
                    "Expected file upload response data to be an object.".into(),
                ));
            }
        };
        let file_id = data.get("file_id").cloned().unwrap_or(Value::Null);
        let file_id_str = match &file_id {
            Value::String(s) if !s.is_empty() => s.clone(),
            other if !other.is_null() => other.to_string(),
            _ => {
                return Err(Error::Other(
                    "File upload response did not include file_id.".into(),
                ));
            }
        };
        let url = self
            .file_blob_url_v1(workspace_id, parent_dir, &file_id_str)
            .await;
        data.insert("workspace_id".into(), json!(workspace_id));
        data.insert("parent_dir".into(), json!(parent_dir));
        data.insert("url".into(), json!(url));
        data.insert("content_type".into(), json!(content_type));
        data.insert("content_length".into(), json!(content.len()));
        Ok(Value::Object(data))
    }

    pub async fn file_blob_url_v1(
        &self,
        workspace_id: &str,
        parent_dir: &str,
        file_id: &str,
    ) -> String {
        format!(
            "{}/api/file_storage/{}/v1/blob/{}/{}",
            self.base_url().await,
            encode_segment(workspace_id),
            encode_segment(parent_dir),
            encode_segment(file_id)
        )
    }

    pub async fn upload_file_multipart(
        &self,
        workspace_id: &str,
        parent_dir: &str,
        content: &[u8],
        content_type: &str,
    ) -> Result<Value> {
        let workspace = path_segment(workspace_id)?;
        let encoded_parent_dir = path_segment(parent_dir)?;
        let file_id = uuid::Uuid::new_v4().to_string();
        let data = self
            .request(
                Method::POST,
                &format!("/api/file_storage/{workspace}/create_upload"),
                None,
                Some(json!({
                    "file_id": file_id,
                    "parent_dir": parent_dir,
                    "content_type": content_type,
                    "file_size": content.len(),
                })),
            )
            .await?;
        let upload_id = data
            .get("upload_id")
            .and_then(Value::as_str)
            .filter(|upload_id| !upload_id.is_empty())
            .map(str::to_string);
        let Some(upload_id) = upload_id else {
            return Err(Error::Other(
                "Create multipart upload response did not include upload_id.".into(),
            ));
        };
        let encoded_upload_id = path_segment(&upload_id)?;

        match self
            .upload_parts_and_complete(
                workspace_id,
                parent_dir,
                &file_id,
                &upload_id,
                content,
                content_type,
            )
            .await
        {
            Ok(data) => Ok(data),
            Err(err) => {
                let _ = self
                    .request(
                        Method::DELETE,
                        &format!(
                            "/api/file_storage/{workspace}/upload/{encoded_parent_dir}/{file_id}/{encoded_upload_id}"
                        ),
                        None,
                        None,
                    )
                    .await;
                Err(err)
            }
        }
    }

    async fn upload_parts_and_complete(
        &self,
        workspace_id: &str,
        parent_dir: &str,
        file_id: &str,
        upload_id: &str,
        content: &[u8],
        content_type: &str,
    ) -> Result<Value> {
        use futures::StreamExt as _;

        let workspace = path_segment(workspace_id)?;
        let encoded_parent_dir = path_segment(parent_dir)?;
        let encoded_upload_id = path_segment(upload_id)?;
        let chunks: Vec<(usize, &[u8])> = content
            .chunks(MULTIPART_CHUNK_SIZE_BYTES)
            .enumerate()
            .map(|(index, bytes)| (index + 1, bytes))
            .collect();
        let mut uploads = Vec::with_capacity(chunks.len());
        for (part_number, bytes) in chunks {
            let path = format!(
                "/api/file_storage/{workspace}/upload_part/{encoded_parent_dir}/{file_id}/{encoded_upload_id}/{part_number}"
            );
            uploads.push(async move {
                let mut attempt = 0u32;
                loop {
                    match self
                        .request_content_inner(
                            Method::PUT,
                            &path,
                            bytes,
                            "application/octet-stream",
                            true,
                        )
                        .await
                    {
                        Ok(data) => {
                            let e_tag = data
                                .get("e_tag")
                                .and_then(Value::as_str)
                                .filter(|e_tag| !e_tag.is_empty())
                                .map(str::to_string);
                            let Some(e_tag) = e_tag else {
                                return Err(Error::Other(format!(
                                    "Upload part {part_number} response did not include e_tag."
                                )));
                            };
                            return Ok::<(usize, String), Error>((part_number, e_tag));
                        }
                        Err(err)
                            if attempt < MULTIPART_MAX_PART_RETRIES
                                && Self::is_transient_part_error(&err) =>
                        {
                            attempt += 1;
                            tokio::time::sleep(Duration::from_secs(1u64 << (attempt - 1))).await;
                        }
                        Err(err) => return Err(err),
                    }
                }
            });
        }
        let results: Vec<Result<(usize, String)>> = futures::stream::iter(uploads)
            .buffer_unordered(MULTIPART_MAX_CONCURRENCY)
            .collect()
            .await;
        let mut parts = Vec::with_capacity(results.len());
        for result in results {
            parts.push(result?);
        }
        parts.sort_by_key(|(part_number, _)| *part_number);
        let parts: Vec<Value> = parts
            .into_iter()
            .map(|(part_number, e_tag)| json!({ "part_number": part_number, "e_tag": e_tag }))
            .collect();
        let data = self
            .request(
                Method::PUT,
                &format!("/api/file_storage/{workspace}/complete_upload"),
                None,
                Some(json!({
                    "file_id": file_id,
                    "parent_dir": parent_dir,
                    "upload_id": upload_id,
                    "parts": parts,
                })),
            )
            .await?;
        let mut data = match data {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        let url = self
            .file_blob_url_v1(workspace_id, parent_dir, file_id)
            .await;
        data.insert("file_id".into(), json!(file_id));
        data.insert("workspace_id".into(), json!(workspace_id));
        data.insert("parent_dir".into(), json!(parent_dir));
        data.insert("url".into(), json!(url));
        data.insert("content_type".into(), json!(content_type));
        data.insert("content_length".into(), json!(content.len()));
        Ok(Value::Object(data))
    }

    fn is_transient_part_error(err: &Error) -> bool {
        matches!(err, Error::Transport(_))
            || matches!(err.status(), Some(status) if status == 429 || status >= 500)
    }

    pub async fn put_presigned(&self, url: &str, content: &[u8], content_type: &str) -> Result<()> {
        self.put_to_storage(url, content, content_type)
            .await
            .map(|_| ())
    }

    pub async fn put_presigned_part(
        &self,
        url: &str,
        content: &[u8],
        content_type: &str,
    ) -> Result<String> {
        match self.put_to_storage(url, content, content_type).await? {
            Some(tag) => Ok(tag),
            None => Err(Error::Other(
                "The file storage took a part of the upload but gave no ETag for it.".into(),
            )),
        }
    }

    async fn put_to_storage(
        &self,
        url: &str,
        content: &[u8],
        content_type: &str,
    ) -> Result<Option<String>> {
        let response = self
            .inner
            .http
            .put(url)
            .header("Content-Type", content_type)
            .body(content.to_vec())
            .send()
            .await?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(response
                .headers()
                .get("etag")
                .and_then(|tag| tag.to_str().ok())
                .map(|tag| tag.trim_matches('"').to_string())
                .filter(|tag| !tag.is_empty()));
        }
        let body = read_body(response, ERROR_ENVELOPE_LIMIT_BYTES)
            .await
            .unwrap_or_default();
        let snippet: String = String::from_utf8_lossy(&body)
            .trim()
            .chars()
            .take(200)
            .collect();
        Err(Error::Other(format!(
            "The file storage refused the upload (HTTP {status}): {snippet}"
        )))
    }

    pub async fn request(
        &self,
        method: Method,
        path: &str,
        params: Option<&[(&str, String)]>,
        json_body: Option<Value>,
    ) -> Result<Value> {
        self.request_inner(method, path, params, json_body, true, &[])
            .await
    }

    pub async fn request_ext(
        &self,
        method: Method,
        path: &str,
        params: Option<&[(&str, String)]>,
        json_body: Option<Value>,
        extra_headers: &[(&str, &str)],
    ) -> Result<Value> {
        self.request_inner(method, path, params, json_body, true, extra_headers)
            .await
    }

    pub async fn read_by_post(&self, path: &str, json_body: Value) -> Result<Value> {
        self.request_answer(Method::POST, path, None, Some(json_body), true, &[], true)
            .await
    }

    pub async fn request_bytes_ext(
        &self,
        method: Method,
        path: &str,
        params: Option<&[(&str, String)]>,
        json_body: Option<Value>,
        extra_headers: &[(&str, &str)],
    ) -> Result<RawResponse> {
        let json_payload = json_body.map(without_null_fields);
        let response = self
            .send(
                &method,
                path,
                params,
                BodyKind::Json(json_payload),
                true,
                extra_headers,
            )
            .await?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let content_type = content_type_of(&response);
        let body = read_body(response, RAW_RESPONSE_LIMIT_BYTES).await?;
        if let Some(err) = raw_body_error(status, content_type.as_deref(), &body) {
            return Err(err);
        }

        Ok(RawResponse {
            status,
            content_type,
            headers,
            body,
        })
    }

    pub async fn download_to<W>(&self, path: &str, sink: &mut W) -> Result<Download>
    where
        W: tokio::io::AsyncWrite + Unpin,
    {
        use tokio::io::AsyncWriteExt as _;

        let mut response = self
            .send(&Method::GET, path, None, BodyKind::Json(None), true, &[])
            .await?;
        let status = response.status().as_u16();
        let content_type = content_type_of(&response);
        let declared_json = content_type
            .as_deref()
            .is_some_and(|ct| ct.contains("json"));
        let mut held: Vec<u8> = Vec::new();
        let mut holding = true;
        let mut bytes = 0u64;
        while let Some(chunk) = response.chunk().await? {
            if !holding {
                sink.write_all(&chunk).await?;
                bytes += chunk.len() as u64;
                continue;
            }
            held.extend_from_slice(&chunk);
            let may_be_error_envelope =
                status >= 400 || declared_json || held.first() == Some(&b'{');
            if may_be_error_envelope && held.len() <= ERROR_ENVELOPE_LIMIT_BYTES {
                continue;
            }
            if status >= 400 {
                break;
            }
            sink.write_all(&held).await?;
            bytes += held.len() as u64;
            held = Vec::new();
            holding = false;
        }
        if holding {
            if let Some(err) = raw_body_error(status, content_type.as_deref(), &held) {
                return Err(err);
            }
            sink.write_all(&held).await?;
            bytes += held.len() as u64;
        }
        sink.flush().await?;
        Ok(Download {
            bytes,
            content_type,
        })
    }

    pub async fn request_content(
        &self,
        method: Method,
        path: &str,
        content: &[u8],
        content_type: &str,
    ) -> Result<Value> {
        self.request_content_inner(method, path, content, content_type, true)
            .await
    }

    async fn request_inner(
        &self,
        method: Method,
        path: &str,
        params: Option<&[(&str, String)]>,
        json_body: Option<Value>,
        allow_reauth: bool,
        extra_headers: &[(&str, &str)],
    ) -> Result<Value> {
        let reads_only = matches!(method, Method::GET | Method::HEAD);
        self.request_answer(
            method,
            path,
            params,
            json_body,
            allow_reauth,
            extra_headers,
            reads_only,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn request_answer(
        &self,
        method: Method,
        path: &str,
        params: Option<&[(&str, String)]>,
        json_body: Option<Value>,
        allow_reauth: bool,
        extra_headers: &[(&str, &str)],
        reads_only: bool,
    ) -> Result<Value> {
        let json_payload = json_body.map(without_null_fields);
        let mut busy_waits = BUSY_SERVER_WAITS.iter();
        let mut retry_later_waits = RETRY_LATER_WAITS.iter();
        loop {
            let response = self
                .send(
                    &method,
                    path,
                    params,
                    BodyKind::Json(json_payload.clone()),
                    allow_reauth,
                    extra_headers,
                )
                .await?;
            let answer = Self::handle_response(response).await;
            let wait = match &answer {
                Err(error) if reads_only && is_server_busy(error) => busy_waits.next(),
                Err(error) if reads_only && is_asked_to_retry_later(error) => {
                    retry_later_waits.next()
                }
                _ => None,
            };
            match wait {
                Some(wait) => tokio::time::sleep(*wait).await,
                None => return answer,
            }
        }
    }

    async fn request_content_inner(
        &self,
        method: Method,
        path: &str,
        content: &[u8],
        content_type: &str,
        allow_reauth: bool,
    ) -> Result<Value> {
        let response = self
            .send(
                &method,
                path,
                None,
                BodyKind::Content {
                    bytes: content,
                    content_type,
                },
                allow_reauth,
                &[],
            )
            .await?;
        Self::handle_response(response).await
    }

    async fn build_url(&self, path: &str, params: Option<&[(&str, String)]>) -> String {
        let mut url = format!("{}{path}", self.base_url().await);
        if let Some(params) = params {
            let separator = if url.contains('?') { '&' } else { '?' };
            let encoded: Vec<String> = params
                .iter()
                .map(|(name, value)| format!("{name}={}", encode_segment(value)))
                .collect();
            if !encoded.is_empty() {
                url.push(separator);
                url.push_str(&encoded.join("&"));
            }
        }
        url
    }

    async fn send(
        &self,
        method: &Method,
        path: &str,
        params: Option<&[(&str, String)]>,
        body: BodyKind<'_>,
        allow_reauth: bool,
        extra_headers: &[(&str, &str)],
    ) -> Result<Response> {
        let idempotent = matches!(
            *method,
            Method::GET | Method::HEAD | Method::PUT | Method::DELETE | Method::OPTIONS
        );
        let reads_only = matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
        let _write_in_flight = (!reads_only && !is_token_grant(path))
            .then(|| WriteInFlight::begin(&self.inner.write_marks));
        let mut attempt = 0u32;
        let mut reauthed = false;
        loop {
            let token_before = self.access_token().await;
            let mut request = self
                .inner
                .http
                .request(method.clone(), self.build_url(path, params).await)
                .header("Accept", "application/json");
            if let Some(token) = token_before.as_ref().filter(|_| !is_token_grant(path)) {
                request = request.bearer_auth(token);
            }
            request = match &body {
                BodyKind::Json(payload) => match payload {
                    Some(payload) => request.json(payload),
                    None => request.header("Content-Type", "application/json"),
                },
                BodyKind::Content {
                    bytes,
                    content_type,
                } => request
                    .header("Content-Type", *content_type)
                    .body(bytes.to_vec()),
            };
            for (name, value) in extra_headers {
                request = request.header(*name, *value);
            }
            let response = request.send().await?;
            let status = response.status();

            if status.is_redirection() && status != StatusCode::NOT_MODIFIED {
                return Err(Error::Other(format!(
                    "The server at {} answered with a redirect (HTTP {}). appf does not follow \
                     redirects; check the server address.",
                    self.base_url().await,
                    status.as_u16()
                )));
            }

            if status == StatusCode::UNAUTHORIZED && allow_reauth && !reauthed {
                reauthed = true;
                if self.reauthenticate(token_before).await {
                    continue;
                }
            }

            let retryable =
                status == StatusCode::TOO_MANY_REQUESTS || (status.is_server_error() && idempotent);
            let budget = if idempotent {
                self.inner.max_retries
            } else {
                1
            };
            if retryable && attempt < budget {
                let delay = self.retry_delay(&response, attempt);
                attempt += 1;
                tokio::time::sleep(delay).await;
                continue;
            }

            return Ok(response);
        }
    }

    async fn reauthenticate(&self, token_before: Option<String>) -> bool {
        let _guard = self.inner.reauth_lock.lock().await;
        if token_before.is_some() && self.access_token().await != token_before {
            return true;
        }
        if self.refresh_token_value().await.is_some()
            && Box::pin(self.refresh_token()).await.is_ok()
        {
            return true;
        }
        if self.email().await.is_some()
            && self.password().await.is_some()
            && Box::pin(self.login()).await.is_ok()
        {
            return true;
        }
        false
    }

    fn retry_delay(&self, response: &Response, attempt: u32) -> Duration {
        let secs = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<f64>().ok())
            .filter(|secs| *secs >= 0.0)
            .map(|secs| secs.min(MAX_RETRY_AFTER_SECS))
            .unwrap_or_else(|| self.inner.backoff_base * 2f64.powi(attempt as i32));
        Duration::from_secs_f64(secs)
    }

    async fn handle_response(response: Response) -> Result<Value> {
        let status = response.status().as_u16();
        let bytes = read_body(response, JSON_RESPONSE_LIMIT_BYTES).await?;
        let text = String::from_utf8_lossy(&bytes);
        let body: Value = match serde_json::from_str(&text) {
            Ok(body) => body,
            Err(_) => {
                let snippet: String = text.trim().chars().take(200).collect();
                return Err(Error::NonJsonBody {
                    status,
                    body_snippet: snippet,
                });
            }
        };

        if status >= 400 {
            if let Value::Object(map) = &body {
                let message = api_error_message(map, status);
                let code = map.get("code").and_then(Value::as_i64);
                return Err(Error::api(message, Some(status), code));
            }
            let message = if text.is_empty() {
                format!("HTTP {status}")
            } else {
                text.into_owned()
            };
            return Err(Error::api(message, Some(status), None));
        }

        if let Value::Object(map) = &body {
            if let Some(code) = map.get("code").and_then(Value::as_i64) {
                if code != 0 {
                    let message = map
                        .get("message")
                        .and_then(Value::as_str)
                        .filter(|message| !message.is_empty())
                        .unwrap_or("AppFlowy error")
                        .to_string();
                    return Err(Error::api(message, Some(status), Some(code)));
                }
            }
        }

        match body {
            Value::Object(mut map) => match map.remove("data") {
                Some(data) => Ok(data),
                None => Ok(Value::Object(map)),
            },
            other => Ok(other),
        }
    }
}

fn without_null_fields(body: Value) -> Value {
    match body {
        Value::Object(map) => {
            Value::Object(map.into_iter().filter(|(_, v)| !v.is_null()).collect())
        }
        other => other,
    }
}

fn api_error_message(map: &serde_json::Map<String, Value>, status: u16) -> String {
    for key in ["message", "msg", "error_description", "error"] {
        if let Some(message) = map
            .get(key)
            .and_then(Value::as_str)
            .filter(|message| !message.is_empty())
        {
            return message.to_string();
        }
    }
    format!("HTTP {status}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reauth_skips_when_token_already_refreshed() {
        let client = AppFlowyClient::new(Some("e".into()), Some("p".into()), "http://127.0.0.1:1");
        client.set_refresh_token(Some("r".into())).await;
        client
            .set_access_token(Some("already-refreshed".into()))
            .await;
        assert!(client.reauthenticate(Some("t".into())).await);
    }

    #[test]
    fn api_error_message_prefers_gotrue_keys() {
        let gotrue = serde_json::json!({
            "code": 400, "msg": "Bad credentials", "error_description": "Invalid login credentials"
        });
        let map = gotrue.as_object().unwrap();
        assert_eq!(api_error_message(map, 400), "Bad credentials");

        let alt = serde_json::json!({ "error_description": "Invalid login credentials" });
        assert_eq!(
            api_error_message(alt.as_object().unwrap(), 400),
            "Invalid login credentials"
        );

        let appflowy = serde_json::json!({ "code": 1026, "message": "workspace limit" });
        assert_eq!(
            api_error_message(appflowy.as_object().unwrap(), 400),
            "workspace limit"
        );

        let empty = serde_json::json!({ "code": 500 });
        assert_eq!(
            api_error_message(empty.as_object().unwrap(), 500),
            "HTTP 500"
        );
    }

    #[tokio::test]
    async fn retry_delay_clamps_huge_retry_after() {
        use httpmock::prelude::*;
        let server = MockServer::start_async().await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        for header in ["inf", "infinity", "1e30", "99999999999999999999", "120"] {
            let mock = server
                .mock_async(|when, then| {
                    when.method(GET).path("/x");
                    then.status(429).header("Retry-After", header.to_string());
                })
                .await;
            let response = client
                .inner
                .http
                .get(format!("{}/x", server.base_url()))
                .send()
                .await
                .expect("mock server responds");
            let delay = client.retry_delay(&response, 0);
            assert!(
                delay <= Duration::from_secs(60),
                "Retry-After: {header} yielded {delay:?}"
            );
            mock.delete_async().await;
        }
    }

    fn row_ids(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|index| format!("r{index}")).collect()
    }

    #[tokio::test]
    async fn row_details_of_many_batches_come_back_in_the_order_asked() {
        use httpmock::prelude::*;
        let server = MockServer::start_async().await;
        let ids = row_ids(0..250);
        let mut batches = Vec::new();
        for (batch, delay_ms) in [(0..100, 150), (100..200, 0), (200..250, 50)] {
            let first = ids[batch.start].clone();
            let joined = ids[batch].join(",");
            let mock = server
                .mock_async(|when, then| {
                    when.method(GET)
                        .path("/api/workspace/ws/database/db/row/detail")
                        .query_param("ids", joined)
                        .query_param("with_doc", "true");
                    then.status(200)
                        .delay(Duration::from_millis(delay_ms))
                        .json_body(serde_json::json!({"code": 0, "data": [{"id": first}]}));
                })
                .await;
            batches.push(mock);
        }
        let client = AppFlowyClient::new(None, None, server.base_url());

        let rows = client
            .get_database_row_details("ws", "db", &ids, Some(true))
            .await
            .expect("every batch is answered");
        assert_eq!(
            rows,
            serde_json::json!([{"id": "r0"}, {"id": "r100"}, {"id": "r200"}])
        );
        for mock in batches {
            mock.assert_async().await;
        }
    }

    #[tokio::test]
    async fn row_details_fail_when_one_batch_fails() {
        use httpmock::prelude::*;
        let server = MockServer::start_async().await;
        let ids = row_ids(0..150);
        server
            .mock_async(|when, then| {
                when.method(GET)
                    .path("/api/workspace/ws/database/db/row/detail")
                    .query_param("ids", ids[..100].join(","));
                then.status(200)
                    .json_body(serde_json::json!({"code": 0, "data": [{"id": "r0"}]}));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET)
                    .path("/api/workspace/ws/database/db/row/detail")
                    .query_param("ids", ids[100..].join(","));
                then.status(404)
                    .json_body(serde_json::json!({"code": 1012, "message": "row not found"}));
            })
            .await;
        let client = AppFlowyClient::new(None, None, server.base_url());

        let err = client
            .get_database_row_details("ws", "db", &ids, None)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "row not found (code 1012, HTTP 404)");
    }

    #[tokio::test]
    async fn answer_with_bytes_that_are_not_utf8_is_still_read() {
        use httpmock::prelude::*;
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/x");
                then.status(200)
                    .body(b"{\"code\": 0, \"data\": {\"name\": \"a\xffb\"}}");
            })
            .await;
        let client = AppFlowyClient::new(None, None, server.base_url());

        let data = client
            .request(reqwest::Method::GET, "/x", None, None)
            .await
            .expect("the answer is read");
        assert_eq!(data, serde_json::json!({"name": "a\u{FFFD}b"}));
    }

    #[tokio::test]
    async fn only_writes_move_the_write_marks() {
        use httpmock::prelude::*;
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.path_includes("/");
                then.status(200).json_body(serde_json::json!({
                    "code": 0, "access_token": "a", "refresh_token": "r"
                }));
            })
            .await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        client.set_refresh_token(Some("r".into())).await;
        let before = client.write_marks();

        client
            .request(reqwest::Method::GET, "/x", None, None)
            .await
            .unwrap();
        client.refresh_token().await.unwrap();
        assert_eq!(client.write_marks(), before);

        client
            .request(reqwest::Method::POST, "/x", None, None)
            .await
            .unwrap();
        assert_ne!(client.write_marks(), before);
    }

    #[tokio::test]
    async fn refresh_token_with_failed_candidate_keeps_stored_token() {
        use httpmock::prelude::*;
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/gotrue/token")
                    .json_body(serde_json::json!({"refresh_token": "typo"}));
                then.status(400)
                    .json_body(serde_json::json!({"code": 400, "msg": "Invalid refresh token"}));
            })
            .await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        client.set_access_token(Some("old-access".into())).await;
        client.set_refresh_token(Some("good".into())).await;

        let err = client
            .refresh_token_with(Some("typo".into()))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Api { .. }), "{err:?}");
        assert_eq!(client.refresh_token_value().await.as_deref(), Some("good"));
        assert_eq!(client.access_token().await.as_deref(), Some("old-access"));
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn refresh_token_with_success_commits_rotated_tokens() {
        use httpmock::prelude::*;
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/gotrue/token")
                    .json_body(serde_json::json!({"refresh_token": "candidate"}));
                then.status(200).json_body(serde_json::json!({
                    "access_token": "new-access",
                    "refresh_token": "new-refresh",
                    "expires_in": 3600,
                }));
            })
            .await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        client.set_access_token(Some("old-access".into())).await;
        client.set_refresh_token(Some("old-refresh".into())).await;

        client
            .refresh_token_with(Some("candidate".into()))
            .await
            .expect("refresh succeeds");
        assert_eq!(client.access_token().await.as_deref(), Some("new-access"));
        assert_eq!(
            client.refresh_token_value().await.as_deref(),
            Some("new-refresh")
        );
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn refresh_token_with_none_uses_stored_token() {
        use httpmock::prelude::*;
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/gotrue/token")
                    .json_body(serde_json::json!({"refresh_token": "stored"}));
                then.status(200).json_body(serde_json::json!({
                    "access_token": "new-access",
                    "refresh_token": "new-refresh",
                }));
            })
            .await;
        let client = AppFlowyClient::new(None, None, server.base_url());
        client.set_refresh_token(Some("stored".into())).await;

        client
            .refresh_token_with(Some(String::new()))
            .await
            .expect("refresh succeeds");
        assert_eq!(
            client.refresh_token_value().await.as_deref(),
            Some("new-refresh")
        );
        mock.assert_async().await;
    }
}
