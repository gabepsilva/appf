//! Database commands
//!
//! Stub: the commands are not written yet.

use appf_core::{Ctx, Error, Result};

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    /// Database commands (not written yet)
    Db,
}

pub async fn run(_ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Db => Err(Error::Other("not written yet".into())),
    }
}
