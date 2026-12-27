use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::create_private_dir;
use crate::error::{Error, Result};
use crate::output::term_safe_line;
use crate::sha256::sha256;

pub(crate) const WAIT_LIMIT: Duration = Duration::from_secs(60);

const BETWEEN_TRIES: Duration = Duration::from_millis(20);

#[derive(Debug)]
pub struct PageLock {
    _file: File,
}

pub(crate) async fn lock_page_in(
    dir: &Path,
    page_id: &str,
    limit: Duration,
) -> Result<Option<PageLock>> {
    let path = lock_file(dir, page_id);
    let file = match open_lock_file(dir, &path) {
        Ok(file) => file,
        Err(error) => {
            warn_of_no_lock(&path, &error);
            return Ok(None);
        }
    };
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(PageLock { _file: file })),
            Err(TryLockError::Error(error)) => {
                warn_of_no_lock(&path, &error);
                return Ok(None);
            }
            Err(TryLockError::WouldBlock) if started.elapsed() >= limit => {
                return Err(Error::Other(format!(
                    "Another appf command on this computer has been changing page {page_id} for more than {} seconds. Nothing was changed; run the command again when that one has ended.",
                    limit.as_secs()
                )))
            }
            Err(TryLockError::WouldBlock) => tokio::time::sleep(BETWEEN_TRIES).await,
        }
    }
}

fn lock_file(dir: &Path, page_id: &str) -> PathBuf {
    let name: String = sha256(page_id.to_ascii_lowercase().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    dir.join(format!("{name}.lock"))
}

fn open_lock_file(dir: &Path, path: &Path) -> std::io::Result<File> {
    create_private_dir(dir)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

fn warn_of_no_lock(path: &Path, error: &std::io::Error) {
    eprintln!(
        "warning: appf cannot lock {}: {error}. The page is changed without the lock, so do not run another command that changes it at the same time, or set APPF_CONFIG_DIR to a folder you can write.",
        term_safe_line(&path.display().to_string())
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(100);

    #[tokio::test]
    async fn a_held_page_is_refused_after_the_wait_limit_and_free_once_released() {
        let dir = tempfile::tempdir().unwrap();
        let held = lock_page_in(dir.path(), "page", SHORT).await.unwrap();
        assert!(held.is_some());
        let error = lock_page_in(dir.path(), "PAGE", SHORT).await.unwrap_err();
        assert!(error.to_string().contains("Nothing was changed"), "{error}");
        drop(held);
        lock_page_in(dir.path(), "page", SHORT).await.unwrap();
    }

    #[tokio::test]
    async fn a_waiting_command_gets_the_page_when_its_holder_ends() {
        let dir = tempfile::tempdir().unwrap();
        let held = lock_page_in(dir.path(), "page", SHORT).await.unwrap();
        let release = async {
            tokio::time::sleep(SHORT).await;
            drop(held);
        };
        let (waited, ()) = tokio::join!(lock_page_in(dir.path(), "page", WAIT_LIMIT), release);
        waited.unwrap();
    }

    #[tokio::test]
    async fn two_pages_do_not_block_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let _one = lock_page_in(dir.path(), "one", SHORT).await.unwrap();
        lock_page_in(dir.path(), "two", SHORT).await.unwrap();
    }

    #[tokio::test]
    async fn a_folder_that_cannot_hold_the_lock_lets_the_command_go_on_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let lock = lock_page_in(&file.join("locks"), "page", SHORT).await;
        assert!(lock.unwrap().is_none());
    }
}
