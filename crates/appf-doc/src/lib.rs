//! Document commands
//!
//! Stub: the commands are not written yet.

use appf_core::{Ctx, Error, Result};

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    /// Document commands (not written yet)
    Doc,
}

pub async fn run(_ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Doc => Err(Error::Other("not written yet".into())),
    }
}
