use std::collections::HashMap;

use serde_json::{json, Value};

use crate::client::{check_base_url, path_segment, same_server, AppFlowyClient, DEFAULT_BASE_URL};
use crate::config::{self, Credentials};
use crate::error::{Error, Result};
use crate::output::str_field;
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

pub struct Ctx {
    pub client: AppFlowyClient,
    pub json: bool,
    workspace_arg: Option<String>,
    source: SessionSource,
    loaded: Option<Credentials>,
    saved_elsewhere: Option<Credentials>,
    allow_http: bool,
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
            client.set_refresh_token(env("APPFLOWY_REFRESH_TOKEN")).await;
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

    pub fn for_test(client: AppFlowyClient, json: bool, workspace: Option<String>) -> Ctx {
        Ctx {
            client,
            json,
            workspace_arg: workspace,
            source: SessionSource::EnvToken,
            loaded: None,
            saved_elsewhere: None,
            allow_http: false,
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
        let params = if params.is_empty() { None } else { Some(params) };
        self.client.request(Method::GET, path, params, None).await
    }

    pub async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        self.client.request(method, path, None, body).await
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
        let kind = if matches.is_empty() { "Unknown" } else { "Ambiguous" };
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
        let workspace_id = path_segment(workspace_id)?;
        self.get(
            &format!("/api/workspace/{workspace_id}/folder"),
            &[("depth", depth.to_string())],
        )
        .await
    }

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

    pub async fn resolve_view_id(&self, workspace_id: &str, path_or_id: &str) -> Result<String> {
        let trimmed = path_or_id.trim_matches('/');
        if is_uuid(trimmed) {
            return Ok(trimmed.to_string());
        }
        let node = self.resolve_path(workspace_id, Some(path_or_id)).await?;
        match str_field(&node, "view_id", "") {
            "" => Err(Error::Other(format!("'{path_or_id}' has no view id"))),
            id if path_segment(id).is_ok_and(|encoded| encoded == id) => Ok(id.to_string()),
            _ => Err(Error::Other(format!(
                "The server sent a view id for '{path_or_id}' that cannot go into a request path; appf does not use it."
            ))),
        }
    }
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
        open.extend(view.get("children").and_then(Value::as_array).into_iter().flatten());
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

    #[test]
    fn finds_nested_view() {
        let tree = json!({"view_id": "r", "children": [
            {"view_id": "a", "children": [{"view_id": "b", "name": "deep", "children": []}]}
        ]});
        assert_eq!(str_field(find_view(&tree, "b").unwrap(), "name", ""), "deep");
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
