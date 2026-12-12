use std::io::Write as _;

#[derive(Debug, Clone, Copy, Default)]
pub struct Progress {
    active: bool,
}

impl Progress {
    pub const fn inactive() -> Self {
        Self { active: false }
    }

    pub fn on_terminal() -> Self {
        use std::io::IsTerminal as _;
        Self {
            active: std::io::stderr().is_terminal(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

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
