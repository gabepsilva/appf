# AGENTS.md

`appf` is a command-line client for AppFlowy Cloud, written in Rust. This repository is a Cargo
workspace: each crate under `crates/` has one job, and the binary is `appf`. `README.md` describes
the commands and the layout.

## Build and check

Run cargo only through `tools/cargo`. Before you say a change is done, the format, clippy, test and
no-comments checks under "Development" in `README.md` pass, with no warnings.

## No comments in Rust code

Rust files under `crates/` hold no comments: no `//`, no `/* */`, no `///` or `//!` doc comments,
no `#[doc = "..."]`. `tools/check-no-comments` finds them and fails.

- Say it in the code: a clear name, a small function, a test whose name states the behaviour.
- Help text of a command or an argument goes in a `clap` attribute: `#[command(about = "...")]`,
  `#[arg(help = "...")]`, `#[value(help = "...")]`.
- What a reader of the repository must know goes in `README.md`, a crate's `COMMANDS.md`, or the
  commit message.


# QA TABLE

Before you test `appf`, or add or fix a bug, read the QA guide:

https://appflowy.psilva.org/AppFlowy-cli/For-AI-Agents-b8ea3ad6-5222-4b70-a97b-713b2f5d131b

Reading it needs no login. Open it in a browser: the text loads with JavaScript, so `curl` gets only
the title.

Follow it, and use its run report and bug report templates.
