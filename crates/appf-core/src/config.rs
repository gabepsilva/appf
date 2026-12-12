//! Files the CLI keeps between runs: the saved session and the default
//! workspace. Both live in the config directory (`APPF_CONFIG_DIR`, else
//! `$XDG_CONFIG_HOME/appf`, else `~/.config/appf`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::Result;

/// A saved session. The password is never stored.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Credentials {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
    /// Absent for a pasted single-sign-on token that came without one.
    #[serde(default)]
    pub refresh_token: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Default workspace (name or id) set by `appf use`.
    #[serde(default)]
    pub workspace: Option<String>,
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
    let text = std::fs::read_to_string(credentials_path()).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write the session with mode 600 on Unix. The file is created with that
/// mode, so the tokens are never readable by other users, even briefly.
pub fn save_credentials(credentials: &Credentials) -> Result<()> {
    let path = credentials_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(credentials)?;
    let tmp = path.with_extension("json.tmp");
    {
        use std::io::Write as _;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(text.as_bytes())?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Delete the saved session. Returns whether a file was there.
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
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(config)?)?;
    Ok(())
}
