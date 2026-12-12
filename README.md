# appf

A command-line client for AppFlowy Cloud, written in Rust. It works with the hosted service and
with a self-hosted server.

`appf` is a fast rewrite based on two open-source projects (see `NOTICE`):

- `weironz/appflowy_mcp` (Apache-2.0): the HTTP client, the Yjs document code and the Markdown
  code are copied from it. Its MCP server part is not here.
- `Cosmin-DB/appflowy-mcp-toolkit` (MIT): command ideas and request shapes.

It was tested against AppFlowy Cloud 0.22.6.

## Build

Run cargo through `tools/cargo`. It caps the number of build jobs and keeps temporary build files
inside `target/`.

```bash
tools/cargo build --release -p appf     # the binary is target/release/appf
tools/cargo test --workspace            # offline tests, no server needed
tools/cargo clippy --workspace --all-targets
```

## Sign in

```bash
appf --base-url https://appflowy.example.com login    # asks for email and password
appf login --email user@example.com < password-file    # for scripts: the password on standard input
appf login --token-file token.json                     # for single sign-on accounts
appf whoami
appf logout                                            # ends the session on the server too
```

- `login` saves tokens only, never the password. The file is `credentials.json` in the
  configuration folder, readable by you alone (mode 600). `appf` makes the folder with mode 700.
- The password is never a command-line argument, so it stays out of the process list and the shell
  history. On a terminal `login` asks for it. A script gives it on standard input, or sets
  `APPFLOWY_PASSWORD`.
- A single sign-on account has no password. Give `--token-file` the access token, or the JSON that
  the web app keeps under `token` in its local storage. `-` reads it from standard input.
- When the server gives new tokens during a command, the saved session is updated.
- `appf` does not use a `credentials.json` that other users can read or write, or that is a
  symbolic link. It prints a warning that says how to fix the file.

The session comes from the first of these that is set:

1. `APPFLOWY_ACCESS_TOKEN` (and optionally `APPFLOWY_REFRESH_TOKEN`);
2. `APPFLOWY_EMAIL` and `APPFLOWY_PASSWORD` (signs in for this one run, saves nothing);
3. the session saved by `appf login`.

The server address comes from `--base-url`, then `APPFLOWY_BASE_URL`, then the saved session.

- The saved session is sent only to the server it was made at. With another server address,
  `appf` says that you are not signed in there; `appf --base-url <URL> login` signs in at that
  server and replaces the saved session. `appf logout` ends the saved session at its own server.
- The server address must start with `https://`. Plain `http://` works for a server on this
  machine (`localhost`, `127.0.0.1`, `::1`); for any other host, pass `--allow-http`.
- `appf` does not follow redirects. Give the final address of the server.

The configuration folder is `APPF_CONFIG_DIR`, else `$XDG_CONFIG_HOME/appf`, else `~/.config/appf`.

## Workspace and paths

```bash
appf workspaces              # * marks the default
appf use "My Workspace"      # save the default
appf -w Other ls             # another workspace for one command
```

A page is named by a PATH: `Space/Page/Sub`. Each part is a name (case does not matter) or a view
id. A view id alone also works. When a name matches twice, the error lists the ids to pick from.

The `doc` commands also take `row:<ROW_ID>`: the body of a database row, the page you see when you
open the row. `appf db rows <DATABASE>` lists the row ids. A row that has no body yet gets one on
the first write.

## Options for every command

| Option | Effect |
|---|---|
| `--json` | Print raw JSON, not the summary for people. Errors are JSON too. |
| `-w, --workspace <NAME_OR_ID>` | The workspace for this one command. |
| `--base-url <URL>` | The server address. |
| `--allow-http` | Accept a plain `http://` server address for a host that is not this machine. |

A command that fails exits with a code other than 0 and prints `error: ...` on standard error.

## Commands

| Command | What it does | Details |
|---|---|---|
| `login`, `logout`, `whoami` | The session. | above |
| `use`, `workspaces` | The default workspace. | above |
| `health` | Checks that the server answers and shows its version. | |
| `ls`, `tree`, `search` | Look at the page tree; full-text search. | [folder](crates/appf-folder/COMMANDS.md) |
| `page create/info/rename/move/trash/restore/delete/duplicate` | Work on pages. | [folder](crates/appf-folder/COMMANDS.md) |
| `trash list`, `space list` | Read only. | [folder](crates/appf-folder/COMMANDS.md) |
| `doc get/blocks/append/rm-block` | Read and change a document. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc video`, `doc image` | Add a video or image block, from a link or an uploaded file. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc add <KIND>` | Add a block of the kind a "/" menu item of the apps makes (36 kinds). | [doc](crates/appf-doc/COMMANDS.md), [kinds](crates/appf-doc/SLASH.md) |
| `save` | Make a new page from Markdown. | [doc](crates/appf-doc/COMMANDS.md) |
| `db list/fields/rows` | Read databases. | [db](crates/appf-db/COMMANDS.md) |
| `db row get/add/upsert/set/rm`, `db field add` | Change rows and fields. | [db](crates/appf-db/COMMANDS.md) |
| `file upload/url/download/info/rm/usage` | File storage. | [file](crates/appf-file/COMMANDS.md) |
| `export`, `import` | Markdown out and in, whole trees. | [sync](crates/appf-sync/COMMANDS.md) |

`appf <command> --help` shows the arguments of each command.

## Examples

```bash
appf tree General --depth 2
appf doc get General/Notes/Meeting
echo "- one more point" | appf doc append General/Notes/Meeting
appf doc video General/Notes/Meeting --file demo.mp4 --name "Demo"
appf db row add QA/Bugs --cell 'Title=Crash on start' --cell 'Done=false'
appf doc video row:a0000008-0000-4000-8000-000000000008 --file run.mp4   # into the row's body
appf export General -o ./general-backup
```

## Safety

- There is no command that empties the trash, and none that creates or deletes a workspace or a
  space, or changes members or sharing.
- `page delete` and `file rm` delete for good and need `--yes`. `db row rm` does not ask.
- `export` never writes into a folder that holds other files.
- `export` never writes outside the destination folder, whatever names and ids the server sends.
  A page whose id is not a UUID is not fetched and is reported as failed.
- `import` uploads only images that sit inside the folder you import (for one file: the folder of
  that file). It skips symbolic links to Markdown files and to folders, with a warning.
- The password and the tokens are never printed. See "Sign in" for where the session is kept and
  which server it is sent to.

## Known limits

- `db row upsert` makes a row that `db rows` lists, but the server does not add it to the views of
  the web app. Use `db row add` for rows people should see.
- Markdown round trip: a nested list gets two extra blank lines after it, and bold text that ends
  in italic text (`**bold *italic***`) comes back with a stray `\*`.
- `file url` percent-encodes the file id. The web app writes the id as it is. Both addresses work.
- `doc add table` and `doc add columns` make empty blocks. Fill them in the app.
- On a terminal, control characters in text from the server are shown as `�`. `--json` and
  output sent to a file or a pipe by `doc get` keep the text as it is.
- A document whose values are nested deeper than 128 levels, that is larger than 64 MB, or that
  holds more than 250 000 shared types, is refused.
- A document in which a list holds text content with characters outside ASCII is refused, because
  reading such a list would never end. Text in the document's own text blocks is not affected.
- A write command refuses a document in which a value it must delete or overwrite holds a nested
  shared type where a plain value belongs. Nothing is written then.
- `file download` has no limit on the size of the file it saves.
- The checks on `credentials.json` (mode, symbolic link) run on Unix only.
- Not tested: Windows and macOS, calendars, very large workspaces.

## Layout

| Crate | Job |
|---|---|
| `appf` | The binary: the command line and the session commands. |
| `appf-core` | HTTP client, session, configuration, path lookup, Yjs and Markdown code. |
| `appf-folder` | Pages, tree, search, trash list. |
| `appf-doc` | Document reading and editing, video and image blocks. |
| `appf-db` | Databases: rows, cells, fields. |
| `appf-file` | File storage. |
| `appf-sync` | Markdown export and import. |

Each command crate exposes `Cmd` (a `clap` sub-command set) and `run(ctx, cmd)`.
