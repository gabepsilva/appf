//! File storage commands
//!
//! Stub: the commands are not written yet.

use appf_core::{Ctx, Error, Result};

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    /// File storage commands (not written yet)
    File,
}

pub async fn run(_ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::File => Err(Error::Other("not written yet".into())),
    }
}
