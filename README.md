# appf

A command-line client for AppFlowy Cloud, written in Rust. It works with the hosted service and
with a self-hosted server.

`appf` is a fast rewrite based on two open-source projects:

- `weironz/appflowy_mcp` (Apache-2.0): the HTTP client, the Yjs document code and the Markdown
  code are copied from it. Its MCP server part is not here.
- `Cosmin-DB/appflowy-mcp-toolkit` (MIT): command ideas and request shapes.

It was tested against AppFlowy Cloud 0.22.6. [SAFETY.md](SAFETY.md) lists what `appf` refuses to do and
how it protects your files and data.

AI agents can use `appf` too: a [skill](#for-ai-agents) teaches them how, whatever the provider.

## Build

Run cargo through `tools/cargo`. It caps the number of build jobs and keeps temporary build files
inside `target/`.

```bash
tools/install                           # release build, installed as ~/.local/bin/appf
tools/install /some/dir                 # ... or into another folder
tools/install --skill                   # ... and link the skill for AI agents
tools/cargo build --release -p appf     # only build: the binary is target/release/appf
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
| `doc get/blocks/append/rm-block` | Read and change a document. `doc blocks --all` lists nested blocks too. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc set-text`, `doc move-block` | Change the text of one block (and the tick of a to-do); move a block with the blocks inside it. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc video`, `doc image` | Add a video or image block, from a link or an uploaded file. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc add <KIND>` | Add a block of the kind a "/" menu item of the apps makes (36 kinds). A table takes a Markdown table or a size; columns take text per column. | [doc](crates/appf-doc/COMMANDS.md), [kinds](crates/appf-doc/SLASH.md) |
| `save` | Make a new page from Markdown. | [doc](crates/appf-doc/COMMANDS.md) |
| `db list/fields/rows` | Read databases. | [db](crates/appf-db/COMMANDS.md) |
| `db row get/add/upsert/set/rm` | Change rows. | [db](crates/appf-db/COMMANDS.md) |
| `db field add/rename/rm`, `db field option add` | Change fields and the options of a select field. | [db](crates/appf-db/COMMANDS.md) |
| `file upload/ls/url/download/info/rm/usage` | File storage. `file ls <PAGE>` lists the stored files of a page with their ids. | [file](crates/appf-file/COMMANDS.md) |
| `export`, `import` | Markdown out and in, whole trees. | [sync](crates/appf-sync/COMMANDS.md) |

`appf <command> --help` shows the arguments of each command.

## Examples

```bash
appf tree General --depth 2
appf doc get General/Notes/Meeting
echo "- one more point" | appf doc append General/Notes/Meeting
appf doc video General/Notes/Meeting --file demo.mp4 --name "Demo"
appf doc blocks General/Notes/Meeting --all                       # block ids, nested ones too
appf doc set-text General/Notes/Meeting 469va5cpHK 'The **new** first line'
appf doc move-block General/Notes/Meeting 469va5cpHK --top
printf '| Step | Done |\n|---|---|\n| Build | yes |\n' | appf doc add General/Notes/Meeting table -
appf doc add General/Notes/Meeting columns --text 'Left' --text 'Right'
appf db row add QA/Bugs --cell 'Title=Crash on start' --cell 'Done=false'
appf db row upsert QA/Bugs --key crash-on-start --cell 'Title=Crash on start'
appf db field rename QA/Bugs note Remarks
appf doc video row:a0000008-0000-4000-8000-000000000008 --file run.mp4   # into the row's body
appf export General -o ./general-backup
```

## For AI agents

[skills/appf](skills/appf/SKILL.md) is a skill that teaches an AI agent to use `appf`. It is plain
Markdown in the open Agent Skills format and is not tied to one AI provider. The agent needs only a
shell with `appf` on the `PATH`, and a session: run `appf login` yourself, so that the password stays
out of the chat.

The agent reads `SKILL.md` first, then only the file for the work in hand:

| File | What it covers |
|---|---|
| [SKILL.md](skills/appf/SKILL.md) | What every task needs: the session, paths, output, and when to ask you first. |
| [read.md](skills/appf/read.md) | Find pages, search, read a page. |
| [write.md](skills/appf/write.md) | Make pages, edit and move blocks, replace content, rename and trash pages. |
| [blocks.md](skills/appf/blocks.md) | Add tables, columns, callouts, code, dates, links and embedded databases. |
| [database.md](skills/appf/database.md) | Rows, cells, fields and select options. |
| [files.md](skills/appf/files.md) | Images, videos and files. |
| [export-import.md](skills/appf/export-import.md) | Markdown out and in. |
| [windows.md](skills/appf/windows.md) | The forms that work in PowerShell. Only an agent on Windows reads it. |

To give it to an agent:

- **The usual folders:** `tools/install --skill` installs `appf` and links the skill into
  `~/.agents/skills`, and into `~/.claude/skills` when `~/.claude` exists. The link points to this
  checkout, so keep the checkout where it is; an update of it updates the skill.
- **Another skills folder:** link or copy `skills/appf` there.
- **An agent without skills:** tell it to read `skills/appf/SKILL.md` before it uses `appf`, for
  example in its instructions file.

The skill tells the agent to ask before it deletes anything. That is advice to the agent and not a
lock: [SAFETY.md](SAFETY.md) lists what `appf` itself refuses.

## Known limits

- `db row upsert` sends the server a key that may differ from yours by an ending, so that the row
  gets an id the web app can show. Another program that upserts with the plain key addresses a
  different row; `--raw-key` sends the key unchanged, and the web app may not show such a row.
  A key must not be empty or hold the character U+001F.
- `db field rm` leaves the grouping of a board alone, and the cells of the deleted field stay in
  the stored rows. `db field rename` refuses a name another field has.
- A new grid starts with three empty rows. That is the server's default.
- `doc move-block` gives the moved block, and the blocks inside it, new ids (the web app moves a
  block the same way) and prints them. It refuses the page itself, a move into itself, a target
  that cannot hold blocks, table rows and cells, columns, and the only block of a column.
- `doc set-text` refuses a block that has no text, and text of several lines except for a code
  block, whose text is kept as it is.
- `doc get` and `export` show every block. A block with no Markdown form is an HTML comment that
  names it, for example `<!-- outline: table of contents of this page -->`. A mention of a page is
  `[Page](view id)`, because a document does not hold page names. A line break inside one block
  is written as `<br>`.
- Markdown round trip: headings, lists, to-dos, quotes, code blocks, tables, images, links, bold,
  italic, strikethrough, underline (`<u>`) and line breaks inside a block (`<br>`) come back as
  they went in. Not kept: italic around bold (`*a **b** c*`), the kind of a toggle, a callout or
  columns, mentions and inline formulas (they come back as links or text), and colours.
- A table without a header row is exported with its first row as the header. A link address with
  spaces or parentheses is exported percent-encoded.
- `doc add table` takes at most 100 rows and 50 columns; `doc add columns` makes 2 to 4 columns.
- An uploaded PNG, JPEG, GIF or WebP image is shown at its own width. An image from a link fills
  the text width.
- On a new page or a new row body, `doc add`, `doc image` and `doc video` replace the empty first
  paragraph. `doc append` leaves it on top.
- `file url` percent-encodes the file id. The web app writes the id as it is. Both addresses work.
- On a terminal, control characters in text from the server are shown as `�`. `--json` and
  output sent to a file or a pipe by `doc get` keep the text as it is.
- A document whose values are nested deeper than 128 levels, that is larger than 64 MB, or that
  holds more than 250 000 shared types, is refused.
- A document in which a list holds text content with characters outside ASCII is refused, because
  reading such a list would never end. Text in the document's own text blocks is not affected.
- A write command refuses a document in which a value it must delete or overwrite holds a nested
  shared type where a plain value belongs. Nothing is written then.
- `file download` has no limit on the size of the file it saves.
- `file url`, `download`, `info` and `rm` take a file id without its ending. When two files
  match, appf refuses and asks for the full id. Put `--` before an id that starts with `-` when
  appf takes it for an option.
- A linked folder inside a re-used export folder is still followed.
- On Windows the hard-link check of `import` is not made.
- The checks on `credentials.json` (mode, symbolic link) run on Unix only.
- Not tested: Windows and macOS, calendars, very large workspaces. The new document and database
  commands were checked against the stored data and the web app's source, not seen in a browser.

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
