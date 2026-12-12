//! Folder tree commands
//!
//! Stub: the commands are not written yet.

use appf_core::{Ctx, Error, Result};

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    /// Folder tree commands (not written yet)
    Ls,
}

pub async fn run(_ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Ls => Err(Error::Other("not written yet".into())),
    }
}
