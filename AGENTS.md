# AGENTS.md

`appf` is a command-line client for AppFlowy Cloud, written in Rust. This repository is a Cargo
workspace: each crate under `crates/` has one job, and the binary is `appf`. `README.md` describes
the commands and the layout.

## Build and check

- Run every cargo command through `tools/cargo`. It caps the number of build jobs.
- Before you say a change is done, these pass:
  - `tools/cargo fmt --all -- --check`;
  - `tools/cargo clippy --workspace --all-targets` with no warnings;
  - `tools/cargo test --workspace`;
  - `tools/check-no-comments`.

## No comments in Rust code

Rust files under `crates/` hold no comments: no `//`, no `/* */`, no `///` or `//!` doc comments,
no `#[doc = "..."]`. `tools/check-no-comments` finds them and fails.

- Say it in the code: a clear name, a small function, a test whose name states the behaviour.
- Help text of a command or an argument goes in a `clap` attribute: `#[command(about = "...")]`,
  `#[arg(help = "...")]`, `#[value(help = "...")]`.
- What a reader of the repository must know goes in `README.md`, a crate's `COMMANDS.md`, or the
  commit message.

## Secrets and private data

- Never print, log or copy a password, a token or the contents of `credentials.json`.
- Personal names, email addresses and home-directory paths stay out of files, commits and logs.
  Tests use made-up values such as `user@example.com`.

## Tests against a real server

- Offline tests with `httpmock` are the default. They need no network.
- A run against a real AppFlowy server writes only under a scratch page made for the test, and
  deletes it afterwards. No command may empty the trash, or create or delete a workspace or a space.

## Commits

- Commit as `AREA: plain sentence`, for example `DOC: doc video takes an index`.
- A commit message describes the change only: no attribution or co-author lines.
- A new dependency is named in the report with the reason.
