use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::client::{
    check_base_url, check_upload_url, path_segment, same_server, AppFlowyClient, DEFAULT_BASE_URL,
};
use crate::config::{self, Credentials};
use crate::error::{Error, Result};
use crate::output::{str_field, term_safe_line};
use crate::page_lock::{self, PageLock};
use crate::Method;

#[derive(Debug, Default, Clone)]
pub struct GlobalOpts {
    pub json: bool,
    pub workspace: Option<String>,
    pub base_url: Option<String>,
    pub allow_http: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionSource {
    None,
    EnvToken,
    EnvPassword,
    File,
}

pub const FOLDER_DEPTH: u32 = 10;
const SHARED_DEPTH: u32 = 50;
const CAN_EDIT: i64 = 30;

pub struct Ctx {
    pub client: AppFlowyClient,
    pub json: bool,
    workspace_arg: Option<String>,
    source: SessionSource,
    loaded: Option<Credentials>,
    saved_elsewhere: Option<Credentials>,
    allow_http: bool,
    folder_snapshot: Mutex<Option<FolderSnapshot>>,
    lock_dir: PathBuf,
}

#[derive(Clone)]
struct FolderSnapshot {
    workspace_id: String,
    write_marks: u64,
    root: Arc<Value>,
}

fn saved_base_url(saved: &Credentials) -> String {
    saved
        .base_url
        .clone()
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
}

fn server_workspace_id(workspace: &Value) -> Result<String> {
    let id = str_field(workspace, "workspace_id", "");
    if is_uuid(id) {
        Ok(id.to_string())
    } else {
        Err(Error::Other(
            "The server sent a workspace id that is not a UUID; appf does not use it.".into(),
        ))
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

pub fn is_uuid(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, &b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

impl Ctx {
    pub async fn connect(opts: GlobalOpts) -> Result<Ctx> {
        let saved = config::load_credentials();
        let base_url = opts
            .base_url
            .clone()
            .or_else(|| env("APPFLOWY_BASE_URL"))
            .or_else(|| saved.as_ref().map(saved_base_url))
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        check_base_url(&base_url, opts.allow_http)?;
        let saved_here = saved
            .as_ref()
            .is_some_and(|saved| same_server(&saved_base_url(saved), &base_url));
        let client = AppFlowyClient::new(env("APPFLOWY_EMAIL"), env("APPFLOWY_PASSWORD"), base_url);

        let mut source = SessionSource::None;
        let mut loaded = None;
        let mut saved_elsewhere = None;
        if let Some(token) = env("APPFLOWY_ACCESS_TOKEN") {
            client.set_access_token(Some(token)).await;
            client
                .set_refresh_token(env("APPFLOWY_REFRESH_TOKEN"))
                .await;
            source = SessionSource::EnvToken;
        } else if client.email().await.is_some() && client.password().await.is_some() {
            source = SessionSource::EnvPassword;
        } else if let Some(creds) = saved.filter(|c| {
            c.access_token.as_deref().is_some_and(|t| !t.is_empty())
                || c.refresh_token.as_deref().is_some_and(|t| !t.is_empty())
        }) {
            if saved_here {
                if client.email().await.is_none() {
                    client.set_email(creds.email.clone()).await;
                }
                client.set_access_token(creds.access_token.clone()).await;
                client.set_refresh_token(creds.refresh_token.clone()).await;
                source = SessionSource::File;
                loaded = Some(creds);
            } else {
                saved_elsewhere = Some(creds);
            }
        }
        Ok(Ctx {
            client,
            json: opts.json,
            workspace_arg: opts.workspace,
            source,
            loaded,
            saved_elsewhere,
            allow_http: opts.allow_http,
            folder_snapshot: Mutex::new(None),
            lock_dir: config::config_dir().join("locks"),
        })
    }

    pub async fn client_for_session_saved_at_another_server(
        &self,
    ) -> Result<Option<AppFlowyClient>> {
        let Some(saved) = &self.saved_elsewhere else {
            return Ok(None);
        };
        let base_url = saved_base_url(saved);
        check_base_url(&base_url, self.allow_http)?;
        let client = AppFlowyClient::new(None, None, base_url);
        client.set_access_token(saved.access_token.clone()).await;
        client.set_refresh_token(saved.refresh_token.clone()).await;
        Ok(Some(client))
    }

    pub fn for_client(client: AppFlowyClient, workspace_id: &str) -> Ctx {
        Ctx {
            lock_dir: config::config_dir().join("locks"),
            ..Ctx::for_test(client, false, Some(workspace_id.to_string()))
        }
    }

    pub fn for_test(client: AppFlowyClient, json: bool, workspace: Option<String>) -> Ctx {
        Ctx {
            client,
            json,
            workspace_arg: workspace,
            source: SessionSource::EnvToken,
            loaded: None,
            saved_elsewhere: None,
            allow_http: false,
            folder_snapshot: Mutex::new(None),
            lock_dir: std::env::temp_dir().join("appf-test-locks"),
        }
    }

    pub fn session_source(&self) -> SessionSource {
        self.source
    }

    pub async fn require_auth(&self) -> Result<()> {
        match self.source {
            SessionSource::None => Err(Error::NotAuthenticated(match &self.saved_elsewhere {
                Some(saved) => {
                    let here = self.client.base_url().await;
                    format!(
                        "Not signed in at {here}. The saved session is for {}, and appf does \
                         not send it to another server. Run `appf --base-url {here} login` to \
                         sign in at {here}.",
                        saved_base_url(saved)
                    )
                }
                None => "Not signed in. Run `appf login`, or set APPFLOWY_ACCESS_TOKEN, or set \
                         APPFLOWY_EMAIL and APPFLOWY_PASSWORD."
                    .into(),
            })),
            SessionSource::EnvPassword => {
                if self.client.access_token().await.is_none() {
                    self.client.login_locked().await?;
                }
                Ok(())
            }
            SessionSource::EnvToken | SessionSource::File => Ok(()),
        }
    }

    pub async fn persist(&self) -> Result<()> {
        let Some(before) = &self.loaded else {
            return Ok(());
        };
        let access = self.client.access_token().await;
        let refresh = self.client.refresh_token_value().await;
        if access == before.access_token && refresh == before.refresh_token {
            return Ok(());
        }
        config::save_credentials(&Credentials {
            email: self.client.email().await,
            base_url: Some(self.client.base_url().await),
            access_token: access,
            refresh_token: refresh,
        })
    }

    pub async fn get(&self, path: &str, params: &[(&str, String)]) -> Result<Value> {
        let params = if params.is_empty() {
            None
        } else {
            Some(params)
        };
        self.client.request(Method::GET, path, params, None).await
    }

    pub async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        self.client.request(method, path, None, body).await
    }

    pub async fn put_presigned(&self, url: &str, content: &[u8], content_type: &str) -> Result<()> {
        check_upload_url(url, self.allow_http)?;
        self.client.put_presigned(url, content, content_type).await
    }

    pub async fn put_presigned_part(
        &self,
        url: &str,
        content: &[u8],
        content_type: &str,
    ) -> Result<String> {
        check_upload_url(url, self.allow_http)?;
        self.client
            .put_presigned_part(url, content, content_type)
            .await
    }

    pub async fn workspaces(&self) -> Result<Vec<Value>> {
        let body = self.get("/api/workspace", &[]).await?;
        Ok(body.as_array().cloned().unwrap_or_default())
    }

    pub async fn resolve_workspace(&self, token: &str) -> Result<Value> {
        let workspaces = self.workspaces().await?;
        if is_uuid(token) {
            for ws in &workspaces {
                if ws.get("workspace_id").and_then(Value::as_str) == Some(token) {
                    return Ok(ws.clone());
                }
            }
            return Ok(json!({"workspace_id": token, "workspace_name": token}));
        }
        let folded = token.to_lowercase();
        let matches: Vec<&Value> = workspaces
            .iter()
            .filter(|ws| str_field(ws, "workspace_name", "").to_lowercase() == folded)
            .collect();
        if matches.len() == 1 {
            return Ok(matches[0].clone());
        }
        let mut names: Vec<&str> = workspaces
            .iter()
            .map(|ws| str_field(ws, "workspace_name", "?"))
            .collect();
        names.sort_unstable();
        let kind = if matches.is_empty() {
            "Unknown"
        } else {
            "Ambiguous"
        };
        Err(Error::Other(format!(
            "{kind} workspace '{token}'. Available: {}",
            names.join(", ")
        )))
    }

    pub async fn workspace_id(&self) -> Result<String> {
        let token = self
            .workspace_arg
            .clone()
            .or_else(|| env("APPFLOWY_WORKSPACE"))
            .or_else(|| config::load_config().workspace.filter(|w| !w.is_empty()));
        if let Some(token) = token {
            if is_uuid(&token) {
                return Ok(token);
            }
            let workspace = self.resolve_workspace(&token).await?;
            return server_workspace_id(&workspace);
        }
        let workspaces = self.workspaces().await?;
        if workspaces.len() == 1 {
            return server_workspace_id(&workspaces[0]);
        }
        Err(Error::Other(
            "No workspace selected. Run `appf use <workspace>` or pass -w <workspace>.".into(),
        ))
    }

    pub async fn folder(&self, workspace_id: &str, depth: u32) -> Result<Value> {
        let segment = path_segment(workspace_id)?;
        let mut root = self
            .get(
                &format!("/api/workspace/{segment}/folder"),
                &[("depth", depth.to_string())],
            )
            .await?;
        if has_no_children(&root) {
            match self.shared_with_me(workspace_id).await {
                Ok(shared) => adopt_children(&mut root, shared),
                Err(e) if e.is_server_failure() => return Err(e),
                Err(_) => {}
            }
        }
        Ok(root)
    }

    async fn shared_with_me(&self, workspace_id: &str) -> Result<Value> {
        let segment = path_segment(workspace_id)?;
        self.get(
            &format!("/api/sharing/workspace/{segment}/view/{segment}"),
            &[("depth", SHARED_DEPTH.to_string())],
        )
        .await
    }

    pub async fn open_view(&self, workspace_id: &str, view_id: &str) -> Result<OpenView> {
        self.open_view_to(workspace_id, view_id, 0).await
    }

    pub async fn open_view_with_children(
        &self,
        workspace_id: &str,
        view_id: &str,
    ) -> Result<OpenView> {
        self.open_view_to(workspace_id, view_id, 1).await
    }

    async fn open_view_to(
        &self,
        workspace_id: &str,
        view_id: &str,
        depth: u32,
    ) -> Result<OpenView> {
        let path = format!(
            "/api/workspace/{}/view/{}",
            path_segment(workspace_id)?,
            path_segment(view_id)?
        );
        let refused = match self.get(&path, &[("depth", depth.to_string())]).await {
            Ok(view) => {
                return Ok(OpenView {
                    view,
                    can_write: true,
                })
            }
            Err(e) if e.is_refused() => e,
            Err(e) => return Err(e),
        };
        let shared = match self.shared_with_me(workspace_id).await {
            Ok(shared) => shared,
            Err(e) if e.is_server_failure() => return Err(e),
            Err(_) => return Err(refused),
        };
        let (view, access_level) = find_shared_view(&shared, view_id, None).ok_or(refused)?;
        Ok(OpenView {
            view: view.clone(),
            can_write: access_level.is_none_or(|level| level >= CAN_EDIT),
        })
    }

    pub async fn folder_tree(&self, workspace_id: &str) -> Result<Arc<Value>> {
        let write_marks = self.client.write_marks();
        let kept = self
            .folder_snapshot
            .lock()
            .ok()
            .and_then(|kept| kept.clone());
        if let Some(kept) =
            kept.filter(|kept| kept.write_marks == write_marks && kept.workspace_id == workspace_id)
        {
            return Ok(kept.root);
        }
        let root = Arc::new(self.folder(workspace_id, FOLDER_DEPTH).await?);
        if let Ok(mut kept) = self.folder_snapshot.lock() {
            *kept = Some(FolderSnapshot {
                workspace_id: workspace_id.to_string(),
                write_marks,
                root: Arc::clone(&root),
            });
        }
        Ok(root)
    }

    pub async fn lock_page(&self, page_id: &str) -> Result<Option<PageLock>> {
        page_lock::lock_page_in(&self.lock_dir, page_id, page_lock::WAIT_LIMIT).await
    }

    pub fn forget_folder_tree(&self) {
        if let Ok(mut kept) = self.folder_snapshot.lock() {
            *kept = None;
        }
    }

    pub async fn resolve_path(&self, workspace_id: &str, path: Option<&str>) -> Result<Value> {
        if path.is_none_or(is_the_workspace_path) {
            return self.folder(workspace_id, FOLDER_DEPTH).await;
        }
        let root = self.folder_tree(workspace_id).await?;
        resolve_in_tree(&root, path)
    }

    pub async fn resolve_view_id(&self, workspace_id: &str, path_or_id: &str) -> Result<String> {
        let id = self
            .resolve_view_or_workspace_id(workspace_id, path_or_id)
            .await?;
        if id == workspace_id || is_the_workspace_path(path_or_id) {
            return Err(names_the_workspace(path_or_id));
        }
        Ok(id)
    }

    pub async fn resolve_view_or_workspace_id(
        &self,
        workspace_id: &str,
        path_or_id: &str,
    ) -> Result<String> {
        let trimmed = path_or_id.trim_matches('/');
        if is_uuid(trimmed) {
            return Ok(trimmed.to_string());
        }
        let root = self.folder_tree(workspace_id).await?;
        let node = locate_in_tree(&root, Some(path_or_id))?;
        match str_field(node, "view_id", "") {
            "" => Err(Error::Other(format!("'{path_or_id}' has no view id"))),
            id if path_segment(id).is_ok_and(|encoded| encoded == id) => Ok(id.to_string()),
            _ => Err(Error::Other(format!(
                "The server sent a view id for '{path_or_id}' that cannot go into a request path; appf does not use it."
            ))),
        }
    }
}

pub struct OpenView {
    pub view: Value,
    pub can_write: bool,
}

fn has_no_children(root: &Value) -> bool {
    root.get("children")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
}

fn adopt_children(root: &mut Value, mut shared: Value) {
    if let (Some(children), Some(map)) = (
        shared.get_mut("children").map(Value::take),
        root.as_object_mut(),
    ) {
        map.insert("children".into(), children);
    }
}

pub fn is_workspace_root(path: &str) -> bool {
    path.split('/').all(str::is_empty)
}

fn is_the_workspace_path(path: &str) -> bool {
    !path.is_empty() && is_workspace_root(path)
}

pub fn names_the_workspace(path: &str) -> Error {
    Error::Validation(format!(
        "'{}' is the workspace itself, not a page. Give a Space/Page path or a view id.",
        term_safe_line(path)
    ))
}

pub fn refuse_an_empty_path(path: &str) -> Result<()> {
    if path.is_empty() {
        return Err(Error::Validation(
            "The path is empty, so it names no page. Give a Space/Page path or a view id; \
             an empty path often comes from a variable that is not set. For the whole workspace, \
             `ls`, `tree` and `export` take no path at all."
                .into(),
        ));
    }
    Ok(())
}

pub fn resolve_in_tree(root: &Value, path: Option<&str>) -> Result<Value> {
    locate_in_tree(root, path).cloned()
}

fn locate_in_tree<'a>(root: &'a Value, path: Option<&str>) -> Result<&'a Value> {
    path.map_or(Ok(()), refuse_an_empty_path)?;
    let segments: Vec<&str> = path
        .unwrap_or("")
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    if let [only] = segments.as_slice() {
        if is_uuid(only) {
            if let Some(found) = find_view(root, only) {
                return Ok(found);
            }
        }
    }
    let mut node = root;
    for segment in segments {
        let children = node
            .get("children")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut matches: Vec<&Value> = children
            .iter()
            .filter(|c| c.get("view_id").and_then(Value::as_str) == Some(segment))
            .collect();
        if matches.is_empty() {
            let folded = segment.to_lowercase();
            matches = children
                .iter()
                .filter(|c| str_field(c, "name", "").to_lowercase() == folded)
                .collect();
        }
        if matches.len() == 1 {
            node = matches[0];
            continue;
        }
        let place = match str_field(node, "name", "") {
            "" => "workspace root",
            name => name,
        };
        if !matches.is_empty() {
            let listing = matches
                .iter()
                .map(|c| {
                    format!(
                        "{} ({})",
                        str_field(c, "name", "?"),
                        str_field(c, "view_id", "?")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::Other(format!(
                "Ambiguous segment '{segment}' under {place}. Use a view id: {listing}"
            )));
        }
        let names = children
            .iter()
            .map(|c| str_field(c, "name", "?"))
            .collect::<Vec<_>>()
            .join(", ");
        let available = if names.is_empty() { "(none)" } else { &names };
        return Err(Error::Other(format!(
            "No '{segment}' under {place}. Children: {available}"
        )));
    }
    Ok(node)
}

fn find_shared_view<'a>(
    node: &'a Value,
    view_id: &str,
    level_of_the_parent: Option<i64>,
) -> Option<(&'a Value, Option<i64>)> {
    let level = node
        .get("access_level")
        .and_then(Value::as_i64)
        .or(level_of_the_parent);
    if node.get("view_id").and_then(Value::as_str) == Some(view_id) {
        return Some((node, level));
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|child| find_shared_view(child, view_id, level))
}

pub fn find_view<'a>(node: &'a Value, view_id: &str) -> Option<&'a Value> {
    if node.get("view_id").and_then(Value::as_str) == Some(view_id) {
        return Some(node);
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|child| find_view(child, view_id))
}

pub fn view_names(node: &Value) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut open = vec![node];
    while let Some(view) = open.pop() {
        let (id, name) = (str_field(view, "view_id", ""), str_field(view, "name", ""));
        if !id.is_empty() && !name.trim().is_empty() {
            names.insert(id.to_string(), name.to_string());
        }
        open.extend(
            view.get("children")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        );
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_shape() {
        assert!(is_uuid("a0000001-0000-4000-8000-000000000001"));
        assert!(!is_uuid("a0000001000040008000000000000001"));
        assert!(!is_uuid("notes"));
    }

    async fn folder_mock(server: &httpmock::MockServer) -> httpmock::Mock<'_> {
        use httpmock::prelude::*;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/api/workspace/ws/folder");
                then.status(200).json_body(json!({"code": 0, "data": {
                    "view_id": "ws", "name": "Workspace", "children": [
                        {"view_id": "space", "name": "Space", "children": [
                            {"view_id": "one", "name": "One", "children": []},
                            {"view_id": "two", "name": "Two", "children": []}
                        ]}
                    ]
                }}));
            })
            .await
    }

    fn ctx_at(server: &httpmock::MockServer) -> Ctx {
        Ctx::for_test(
            AppFlowyClient::new(None, None, server.base_url()),
            false,
            None,
        )
    }

    #[tokio::test]
    async fn paths_resolved_one_after_another_ask_for_the_folder_once() {
        let server = httpmock::MockServer::start_async().await;
        let folder = folder_mock(&server).await;
        let ctx = ctx_at(&server);

        assert_eq!(ctx.resolve_view_id("ws", "Space/One").await.unwrap(), "one");
        assert_eq!(
            ctx.resolve_view_id("ws", "/space/two/").await.unwrap(),
            "two"
        );
        let node = ctx.resolve_path("ws", Some("Space")).await.unwrap();
        assert_eq!(str_field(&node, "view_id", ""), "space");
        assert_eq!(node["children"].as_array().map(Vec::len), Some(2));
        let err = ctx.resolve_view_id("ws", "Space/Three").await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "No 'Three' under Space. Children: One, Two"
        );
        folder.assert_calls_async(1).await;
    }

    #[tokio::test]
    async fn a_write_makes_the_next_path_ask_for_the_folder_again() {
        use httpmock::prelude::*;
        let server = httpmock::MockServer::start_async().await;
        let folder = folder_mock(&server).await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/api/workspace/ws/page-view");
                then.status(200).json_body(json!({"code": 0, "data": {}}));
            })
            .await;
        let ctx = ctx_at(&server);

        ctx.resolve_view_id("ws", "Space/One").await.unwrap();
        ctx.send(
            crate::Method::POST,
            "/api/workspace/ws/page-view",
            Some(json!({})),
        )
        .await
        .unwrap();
        ctx.resolve_view_id("ws", "Space/One").await.unwrap();
        folder.assert_calls_async(2).await;
    }

    #[tokio::test]
    async fn another_workspace_and_the_whole_tree_ask_for_the_folder_themselves() {
        use httpmock::prelude::*;
        let server = httpmock::MockServer::start_async().await;
        let folder = folder_mock(&server).await;
        let other = server
            .mock_async(|when, then| {
                when.method(GET).path("/api/workspace/other/folder");
                then.status(200).json_body(json!({"code": 0, "data": {
                    "view_id": "other", "children": [{"view_id": "o1", "name": "One", "children": []}]
                }}));
            })
            .await;
        let ctx = ctx_at(&server);

        assert_eq!(ctx.resolve_view_id("ws", "Space/One").await.unwrap(), "one");
        assert_eq!(ctx.resolve_view_id("other", "One").await.unwrap(), "o1");
        other.assert_calls_async(1).await;
        let root = ctx.resolve_path("ws", None).await.unwrap();
        assert_eq!(str_field(&root, "view_id", ""), "ws");
        folder.assert_calls_async(2).await;
    }

    #[test]
    fn finds_nested_view() {
        let tree = json!({"view_id": "r", "children": [
            {"view_id": "a", "children": [{"view_id": "b", "name": "deep", "children": []}]}
        ]});
        assert_eq!(
            str_field(find_view(&tree, "b").unwrap(), "name", ""),
            "deep"
        );
        assert!(find_view(&tree, "zz").is_none());
    }

    #[test]
    fn names_every_view_of_the_tree_that_has_a_name() {
        let tree = json!({"view_id": "r", "name": "", "children": [
            {"view_id": "a", "name": "Notes", "children": [{"view_id": "b", "name": "Deep"}]}
        ]});
        let expected = HashMap::from([
            ("a".to_string(), "Notes".to_string()),
            ("b".to_string(), "Deep".to_string()),
        ]);
        assert_eq!(view_names(&tree), expected);
    }
}
