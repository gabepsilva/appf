use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Result;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Credentials {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub workspace: Option<String>,
}

pub const CHECKS_WHO_CAN_READ: bool = cfg!(unix);

pub fn missing_reader_check_warning(checked: bool) -> Option<&'static str> {
    (!checked).then_some(
        "appf cannot check on this system who can read the credentials file; keep it in your \
         own user profile folder",
    )
}

pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("APPF_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("appf");
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .unwrap_or_default();
    PathBuf::from(home).join(".config").join("appf")
}

pub fn credentials_path() -> PathBuf {
    config_dir().join("credentials.json")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn load_credentials() -> Option<Credentials> {
    let text = read_private_file(&credentials_path())?;
    serde_json::from_str(&text).ok()
}

fn path_without_home(path: &Path) -> String {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from);
    match home.and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn read_private_file(path: &Path) -> Option<String> {
    use std::io::Read as _;

    let found = std::fs::symlink_metadata(path).ok()?;
    let shown = path_without_home(path);
    if !found.file_type().is_file() {
        eprintln!(
            "warning: the saved session is not used: {shown} is a symbolic link or not a regular \
             file. Remove it and sign in again with `appf login`."
        );
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let opened = file.metadata().ok()?;
    if !is_private_to_this_user(&found, &opened) {
        eprintln!(
            "warning: the saved session is not used: other users can read or write {shown}. \
             To fix it, run `chmod 600 {shown}`."
        );
        return None;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(text)
}

#[cfg(unix)]
fn is_private_to_this_user(found: &std::fs::Metadata, opened: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let same_file = (found.dev(), found.ino()) == (opened.dev(), opened.ino());
    same_file && opened.mode() & 0o077 == 0
}

#[cfg(not(unix))]
fn is_private_to_this_user(_found: &std::fs::Metadata, _opened: &std::fs::Metadata) -> bool {
    true
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)
}

pub fn temporary_sibling(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()))
}

fn write_new_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

fn replace_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        create_private_dir(parent)?;
    }
    let temporary = temporary_sibling(path);
    let written = write_new_private_file(&temporary, bytes)
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    Ok(written?)
}

pub fn save_credentials(credentials: &Credentials) -> Result<()> {
    let text = serde_json::to_string_pretty(credentials)?;
    replace_private_file(&credentials_path(), text.as_bytes())
}

pub fn delete_credentials() -> Result<bool> {
    match std::fs::remove_file(credentials_path()) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

pub fn load_config() -> Config {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_config(config: &Config) -> Result<()> {
    let text = serde_json::to_string_pretty(config)?;
    replace_private_file(&config_path(), text.as_bytes())
}
