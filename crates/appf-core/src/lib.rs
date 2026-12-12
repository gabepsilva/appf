//! Shared code for the `appf` AppFlowy CLI.
//!
//! `client`, `error`, `b64`, `delta`, `collab`, `collab_doc`, `collab_edit`,
//! `markdown` and `render` come from weironz/appflowy_mcp (Apache-2.0), see
//! NOTICE. `config`, `ctx` and `output` are new.

pub mod b64;
pub mod client;
pub mod collab;
pub mod collab_doc;
pub mod collab_edit;
pub mod config;
pub mod ctx;
pub mod delta;
pub mod error;
pub mod markdown;
pub mod output;
pub mod render;

pub use client::AppFlowyClient;
pub use ctx::{Ctx, GlobalOpts};
pub use error::{Error, Result};
pub use reqwest::Method;
