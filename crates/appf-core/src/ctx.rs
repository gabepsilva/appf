//! What every command gets: a signed-in client, the output mode, and the
//! workspace and path lookups.
//!
//! Where the session comes from, first match wins:
//! 1. `APPFLOWY_ACCESS_TOKEN` (and optionally `APPFLOWY_REFRESH_TOKEN`);
//! 2. `APPFLOWY_EMAIL` + `APPFLOWY_PASSWORD` (signs in, stores nothing);
//! 3. the session saved by `appf login`.
//!
//! The server address: `--base-url`, then `APPFLOWY_BASE_URL`, then the saved
//! session, then the AppFlowy cloud default.

use serde_json::{json, Value};

use crate::client::{AppFlowyClient, DEFAULT_BASE_URL};
use crate::config::{self, Credentials};
use crate::error::{Error, Result};
use crate::output::str_field;
use crate::Method;

/// Options given before the command name.
#[derive(Debug, Default, Clone)]
pub struct GlobalOpts {
    pub json: bool,
    pub workspace: Option<String>,
    pub base_url: Option<String>,
}

/// Where the session in use came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionSource {
    None,
    EnvToken,
    EnvPassword,
    File,
}

pub struct Ctx {
    pub client: AppFlowyClient,
    /// `--json`: print raw JSON, not the human summary.
    pub json: bool,
    workspace_arg: Option<String>,
    source: SessionSource,
    /// Tokens as loaded from the file, to notice a refresh and save it.
    loaded: Option<Credentials>,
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
    /// Build the client and load a session if one is available. Does not fail
    /// when there is none: `login` and `health` run without one.
    pub async fn connect(opts: GlobalOpts) -> Ctx {
        let saved = config::load_credentials();
        let base_url = opts
            .base_url
            .clone()
            .or_else(|| env("APPFLOWY_BASE_URL"))
            .or_else(|| saved.as_ref().and_then(|c| c.base_url.clone()))
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        let client = AppFlowyClient::new(env("APPFLOWY_EMAIL"), env("APPFLOWY_PASSWORD"), base_url);

        let mut source = SessionSource::None;
        let mut loaded = None;
        if let Some(token) = env("APPFLOWY_ACCESS_TOKEN") {
            client.set_access_token(Some(token)).await;
            client.set_refresh_token(env("APPFLOWY_REFRESH_TOKEN")).await;
            source = SessionSource::EnvToken;
        } else if client.email().await.is_some() && client.password().await.is_some() {
            source = SessionSource::EnvPassword;
        } else if let Some(creds) = saved.filter(|c| {
            c.access_token.as_deref().is_some_and(|t| !t.is_empty())
                || c.refresh_token.as_deref().is_some_and(|t| !t.is_empty())
        }) {
            if client.email().await.is_none() {
                client.set_email(creds.email.clone()).await;
            }
            client.set_access_token(creds.access_token.clone()).await;
            client.set_refresh_token(creds.refresh_token.clone()).await;
            source = SessionSource::File;
            loaded = Some(creds);
        }
        Ctx {
            client,
            json: opts.json,
            workspace_arg: opts.workspace,
            source,
            loaded,
        }
    }

    /// A context around a ready client, for tests.
    pub fn for_test(client: AppFlowyClient, json: bool, workspace: Option<String>) -> Ctx {
        Ctx {
            client,
            json,
            workspace_arg: workspace,
            source: SessionSource::EnvToken,
            loaded: None,
        }
    }

    pub fn session_source(&self) -> SessionSource {
        self.source
    }

    /// Make sure there is a session; sign in when only email and password
    /// were given.
    pub async fn require_auth(&self) -> Result<()> {
        match self.source {
            SessionSource::None => Err(Error::NotAuthenticated(
                "Not signed in. Run `appf login`, or set APPFLOWY_ACCESS_TOKEN, or set \
                 APPFLOWY_EMAIL and APPFLOWY_PASSWORD."
                    .into(),
            )),
            SessionSource::EnvPassword => {
                if self.client.access_token().await.is_none() {
                    self.client.login_locked().await?;
                }
                Ok(())
            }
            SessionSource::EnvToken | SessionSource::File => Ok(()),
        }
    }

    /// Save the session when the server gave new tokens during this run.
    /// Only a session that came from the file is written back.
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

    /// GET a JSON endpoint; `params` are query parameters.
    pub async fn get(&self, path: &str, params: &[(&str, String)]) -> Result<Value> {
        let params = if params.is_empty() { None } else { Some(params) };
        self.client.request(Method::GET, path, params, None).await
    }

    /// Send a JSON body with the given method.
    pub async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        self.client.request(method, path, None, body).await
    }

    pub async fn workspaces(&self) -> Result<Vec<Value>> {
        let body = self.get("/api/workspace", &[]).await?;
        Ok(body.as_array().cloned().unwrap_or_default())
    }

    /// A workspace by id or by name (case does not matter).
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
        let kind = if matches.is_empty() { "Unknown" } else { "Ambiguous" };
        Err(Error::Other(format!(
            "{kind} workspace '{token}'. Available: {}",
            names.join(", ")
        )))
    }

    /// The workspace id to work in: `-w`, else `APPFLOWY_WORKSPACE`, else the
    /// default saved by `appf use`, else the only workspace there is.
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
            return Ok(str_field(&workspace, "workspace_id", "").to_string());
        }
        let workspaces = self.workspaces().await?;
        if workspaces.len() == 1 {
            return Ok(str_field(&workspaces[0], "workspace_id", "").to_string());
        }
        Err(Error::Other(
            "No workspace selected. Run `appf use <workspace>` or pass -w <workspace>.".into(),
        ))
    }

    /// The folder tree of a workspace, `depth` levels deep.
    pub async fn folder(&self, workspace_id: &str, depth: u32) -> Result<Value> {
        self.get(
            &format!("/api/workspace/{workspace_id}/folder"),
            &[("depth", depth.to_string())],
        )
        .await
    }

    /// Find a view in the folder tree.
    ///
    /// `path` is `/`-separated; each part is a name (case does not matter) or
    /// a view id. Empty means the workspace root. A path that is one view id
    /// is looked up anywhere in the tree.
    pub async fn resolve_path(&self, workspace_id: &str, path: Option<&str>) -> Result<Value> {
        let root = self.folder(workspace_id, 10).await?;
        let segments: Vec<&str> = path
            .unwrap_or("")
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if let [only] = segments.as_slice() {
            if is_uuid(only) {
                if let Some(found) = find_view(&root, only) {
                    return Ok(found.clone());
                }
            }
        }
        let mut node = root;
        for segment in segments {
            let children = node
                .get("children")
                .and_then(Value::as_array)
                .cloned()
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
                node = matches[0].clone();
                continue;
            }
            let place = match str_field(&node, "name", "") {
                "" => "workspace root",
                name => name,
            };
            if !matches.is_empty() {
                let listing = matches
                    .iter()
                    .map(|c| format!("{} ({})", str_field(c, "name", "?"), str_field(c, "view_id", "?")))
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

    /// The view id for a path. A bare id is returned as given, with no
    /// lookup, so ids that are not in the folder tree (a database row's
    /// document, for example) work too.
    pub async fn resolve_view_id(&self, workspace_id: &str, path_or_id: &str) -> Result<String> {
        let trimmed = path_or_id.trim_matches('/');
        if is_uuid(trimmed) {
            return Ok(trimmed.to_string());
        }
        let node = self.resolve_path(workspace_id, Some(path_or_id)).await?;
        match str_field(&node, "view_id", "") {
            "" => Err(Error::Other(format!("'{path_or_id}' has no view id"))),
            id => Ok(id.to_string()),
        }
    }
}

/// Depth-first search of a folder tree for a view id.
pub fn find_view<'a>(node: &'a Value, view_id: &str) -> Option<&'a Value> {
    if node.get("view_id").and_then(Value::as_str) == Some(view_id) {
        return Some(node);
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|child| find_view(child, view_id))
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

    #[test]
    fn finds_nested_view() {
        let tree = json!({"view_id": "r", "children": [
            {"view_id": "a", "children": [{"view_id": "b", "name": "deep", "children": []}]}
        ]});
        assert_eq!(str_field(find_view(&tree, "b").unwrap(), "name", ""), "deep");
        assert!(find_view(&tree, "zz").is_none());
    }
}
