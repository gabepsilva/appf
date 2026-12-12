//! Markdown export and import
//!
//! Stub: the commands are not written yet.

use appf_core::{Ctx, Error, Result};

#[derive(Debug, clap::Subcommand)]
pub enum Cmd {
    /// Markdown export and import (not written yet)
    Export,
}

pub async fn run(_ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Export => Err(Error::Other("not written yet".into())),
    }
}
