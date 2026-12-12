//! A plain progress line on standard error, in place of the MCP progress
//! notifications the source project sent.

use std::io::Write as _;

/// Reports `"<verb> <done>/<total> pages"` on standard error when active.
#[derive(Debug, Clone, Copy, Default)]
pub struct Progress {
    active: bool,
}

impl Progress {
    /// A reporter that prints nothing.
    pub const fn inactive() -> Self {
        Self { active: false }
    }

    /// A reporter that prints when standard error is a terminal.
    pub fn on_terminal() -> Self {
        use std::io::IsTerminal as _;
        Self {
            active: std::io::stderr().is_terminal(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Rewrite the progress line; ends it with a newline when done.
    pub async fn report(&self, done: usize, total: usize, verb: &str) {
        if !self.active {
            return;
        }
        let mut err = std::io::stderr();
        let _ = write!(err, "\r{verb} {done}/{total} pages");
        if done >= total {
            let _ = writeln!(err);
        }
        let _ = err.flush();
    }
}
