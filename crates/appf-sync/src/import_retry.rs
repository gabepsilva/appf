use std::path::Path;
use std::time::Duration;

use appf_core::output::term_safe_line;
use appf_core::Error;

pub const IMPORT_TRIES: u32 = 3;
pub const WAIT_BEFORE_TRY_AGAIN: Duration = Duration::from_secs(1);

pub fn server_asks_to_retry(why: &str) -> bool {
    why.to_lowercase().contains("retry")
}

pub fn wait_after_failed_try(try_number: u32) -> Duration {
    WAIT_BEFORE_TRY_AGAIN * try_number
}

pub fn shell_word(text: &str) -> String {
    let plain = |ch: char| ch.is_ascii_alphanumeric() || "-_./".contains(ch);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

pub fn import_command(
    workspace_id: &str,
    parent_view_id: &str,
    local: &Path,
    extra: &[&str],
) -> String {
    let mut words = vec![
        "appf".to_string(),
        "--workspace".to_string(),
        shell_word(workspace_id),
        "import".to_string(),
        shell_word(parent_view_id),
        shell_word(&local.to_string_lossy()),
    ];
    words.extend(extra.iter().map(|word| shell_word(word)));
    words.join(" ")
}

pub struct FailedTry<'a> {
    pub what: &'a str,
    pub why: &'a str,
    pub try_number: u32,
}

impl FailedTry<'_> {
    pub fn trying_again_note(&self) -> String {
        format!(
            "The server did not import {}: {}. Nothing of it was left under the page, so appf \
             tries again (try {} of {IMPORT_TRIES}).",
            self.what,
            term_safe_line(self.why),
            self.try_number + 1
        )
    }

    pub fn out_of_tries(&self, command: &str) -> Error {
        Error::Other(format!(
            "The server did not import {} in {IMPORT_TRIES} tries: {}. Nothing of it was left under the \
             page. Run the same import again later: {command}",
            self.what, self.why
        ))
    }

    pub fn may_have_left(
        &self,
        parent_view_id: &str,
        pages: &[(String, String)],
        command: &str,
    ) -> Error {
        let listed: Vec<String> = pages
            .iter()
            .map(|(view_id, name)| format!("{view_id}  {name}"))
            .collect();
        Error::Other(format!(
            "The server did not import {}: {}. These pages appeared under {parent_view_id} while \
             it tried, and may be a part of it: {}. appf did not try again. Look at them with \
             `appf ls {parent_view_id}`, move what is not wanted to the trash with \
             `appf page trash VIEW_ID`, then run the same import again: {command}",
            self.what,
            self.why,
            listed.join(", ")
        ))
    }
}
