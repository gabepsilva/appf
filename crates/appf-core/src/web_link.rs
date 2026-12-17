const OFFICIAL_SERVER: &str = "beta.appflowy.cloud";
const OFFICIAL_WEB_APP: &str = "https://appflowy.com";

pub fn web_app_origin(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    let host = host_of(trimmed);
    if host.as_deref() == Some(OFFICIAL_SERVER) {
        return OFFICIAL_WEB_APP.to_string();
    }
    trimmed.to_string()
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host_port = rest.split(['/', '?', '#']).next()?;
    let host = host_port.rsplit_once('@').map_or(host_port, |(_, h)| h);
    let host = host.split(':').next()?;
    Some(host.to_ascii_lowercase())
}

pub fn page_link(base_url: &str, workspace_id: &str, view_id: &str) -> String {
    format!("{}/app/{workspace_id}/{view_id}", web_app_origin(base_url))
}

pub fn published_link(base_url: &str, namespace: &str, publish_name: &str) -> String {
    format!("{}/{namespace}/{publish_name}", web_app_origin(base_url))
}

pub fn invite_link(base_url: &str, code: &str) -> String {
    format!("{}/app/invited/{code}", web_app_origin(base_url))
}
