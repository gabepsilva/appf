<h1 align="center">appf</h1>

<p align="center">
  <b>Your AI agents do the work. appf puts it on a page you'll enjoy reading.</b><br>
  Reports with screenshots, videos, tables and boards, in <a href="https://appflowy.com">AppFlowy</a>, on your own server if you like.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-blue"></a>
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-orange?logo=rust&logoColor=white">
  <img alt="Tested with AppFlowy Cloud 0.22.6" src="https://img.shields.io/badge/AppFlowy%20Cloud-0.22.6-8b5cf6">
  <img alt="Runs on Linux, macOS and Windows" src="https://img.shields.io/badge/runs%20on-Linux%20%7C%20macOS%20%7C%20Windows-2ea44f">
  <a href="#for-ai-agents"><img alt="Agent skill included" src="https://img.shields.io/badge/agent%20skill-included-ff69b4"></a>
  <a href="https://github.com/gabepsilva/appf"><img alt="GitHub stars" src="https://img.shields.io/github/stars/gabepsilva/appf?style=flat&logo=github&label=stars"></a>
</p>

<p align="center">
  <a href="#why-appflowy"><b>Why AppFlowy</b></a> •
  <a href="#goal"><b>The goal</b></a> •
  <a href="#beyond-the-mcp"><b>Beyond the MCP</b></a> •
  <a href="#quick-start"><b>Quick start</b></a> •
  <a href="#for-ai-agents"><b>AI agents</b></a> •
  <a href="#commands"><b>Commands</b></a> •
  <a href="SAFETY.md"><b>Safety</b></a>
</p>

<p align="center">
  <img src="docs/images/agent-report.png" width="820" alt="An AppFlowy page called Checkout redesign, with a cover, a note that it is ready for review, before and after screenshots side by side, and a coloured table of test results">
</p>

<p align="center"><sub>An example report. Everything on the page was put there with <code>appf</code>; the shop and its results are made up.</sub></p>

## 🏡 One good-looking home for your agents' work

Agents build fast. Knowing what they built, and whether it works, is the slow part. With `appf`, each
agent writes up its work in AppFlowy: what changed, how it looks, what was tested, and the
screenshots, videos and PDF files that prove it.

You open a page, look, leave a comment and move the card. With several agents at work, one board shows
what is ready for you.

<p align="center">
  <img src="docs/images/agent-board.png" width="820" alt="An AppFlowy board called Agent work, with picture cards in the columns In progress, Ready for review and Approved">
</p>

<a id="run-by-agents"></a>

## 🤖 This project is run by agents, with `appf`

AI agents build `appf`, and they use `appf` to manage the work. In our AppFlowy workspace they file bugs,
fix them, answer comments, and test each release with the evidence attached: more than 350 test cases and
130 bugs so far. A person reads the pages, decides what gets fixed and leaves comments.

**👀 [See it for yourself: our public AppFlowy page](https://appflowy.psilva.org/AppFlowy-cli)**, no account
needed. There you can also see some of our [test runs](https://appflowy.psilva.org/AppFlowy-cli/test-runs)
and [test cases](https://appflowy.psilva.org/AppFlowy-cli/test-cases), and how we
[release](https://appflowy.psilva.org/AppFlowy-cli/release-process).

The agents learn `appf` from the [skill in this repository](#for-ai-agents). Give the same skill to your
agents and they can work this way too.

<a id="why-appflowy"></a>

## 💜 Why AppFlowy

- **It is a pleasure to read.** Covers, callouts, columns, galleries, boards, calendars and charts turn a
  report into something people want to open.
- **It can live on your own server.** Your files stay with you, and the size of your disk decides how many
  screenshots and videos you keep. The number of people who can join depends on your AppFlowy plan.
- **People and agents share the same pages.** What an agent writes, you can edit in the app, and the
  other way round.

<a id="goal"></a>

## 🎯 The goal: what you can make, your agent can make

An agent's page should be as rich and as careful as one a person made by hand in the app. So we measure
`appf` against the AppFlowy web app:

- **Feature by feature.** When the web app can do something and `appf` cannot, we count it as a bug.
- **Pixel by pixel.** We make the same blocks both ways and compare the pictures and the stored data.
- **Template by template.** We rebuild AppFlowy's own templates with `appf` and write down every
  difference.

It is not finished, and the differences we find are what we work on next.

> [!NOTE]
> `appf` is an independent project. It is not made or endorsed by AppFlowy.

<a id="beyond-the-mcp"></a>

## 🚀 What AppFlowy's MCP cannot do

AppFlowy has an official MCP server, and it is good at reading, writing text and filling in databases.
`appf` is for the rest: the things that make a page look finished, and the things around the page.

| Your agent wants to | `appf` | AppFlowy's MCP |
|---|:---:|:---:|
| 📸 Upload a screenshot, a video or a PDF from its computer and show it on the page | ✅ | ❌ |
| 🖼️ Give a page a cover | ✅ | ❌ |
| 🎨 Colour text, blocks and the rows and columns of a table, and choose fonts | ✅ | ❌ |
| 📐 Put things side by side in columns, and set how wide they are | ✅ | ❌ |
| 🧱 Move a block, or turn it into another kind, without deleting it | ✅ | ❌ |
| 🗂️ Set up a view: hide and resize fields, group a board, change the layout | ✅ | ❌ |
| 📋 Add a row from a row template | ✅ | ❌ |
| ⏪ Go back to an earlier version of a page | ✅ | ❌ |
| 🌐 Publish a page to the web, or share it with people and groups | ✅ | ❌ |
| 📦 Import Word, PDF, HTML, CSV, Notion and Confluence; export to Markdown and PDF | ✅ | ❌ |
| 🏠 Create spaces, and manage members and groups | ✅ | ❌ |
| 🔀 Work in several workspaces with one sign-in | ✅ | ❌ |

On your own server, the MCP also needs an AppFlowy One, Team or Enterprise licence. `appf` does not.

The MCP has a few things that `appf` does not have yet, such as the settings of charts and dashboards and
the sharing links of forms. You can use both.

<sub>Compared in December 2026 with the 45 tools in
<a href="https://github.com/AppFlowy-IO/appflowy-ai-plugins">AppFlowy's own list</a> of 5 November 2026. ❌ means
that no tool in the list offers it.</sub>

## ✨ What your agents can do

| | |
|---|---|
| 🔎 **Discover** | Walk the page tree and search the full text of a workspace. |
| 📝 **Write** | Read and edit documents as Markdown, block by block, with tables, columns, callouts and video. |
| 🗃️ **Databases** | Filter, sort and search rows, with formulas and rollups worked out; add rows, also from a row template, upsert and change them; set up fields, form questions and views: tabs, layouts, groups, calendars and timelines. Comment on rows. |
| 🎨 **Pages** | Give a page an icon (or a random one), a cover and a width, lock it, go back to a saved version, keep it in Favorites; create, copy and delete spaces, and give one an icon, a colour and its access. |
| 📎 **Files** | Upload, download and list stored files. |
| 🔄 **Move in and out** | Export whole trees to Markdown or a page to PDF; import Markdown, text, CSV, HTML, Word and PDF files and Notion or Confluence exports. |
| 🌐 **Share** | Publish a page to the web and set the site's namespace and homepage, share it with people and groups, manage the members and groups, ask for and approve access; read the notification inbox and keep and search quick notes. |
| 🔐 **Sign in your way** | Password, single sign-on in the browser, or a token. |
| 🤖 **AI ready** | `--json` on every command, and a skill that teaches an agent to use it. |
| 🛡️ **Careful** | [It refuses](SAFETY.md) to do what could lose your data. |

<a id="quick-start"></a>

## ⚡ Quick start

1. Install `appf` and sign in, as shown below.
2. Give your agent the [appf skill](#for-ai-agents). Any agent that can run commands can use it.
3. Ask: *"Write up what you just built in AppFlowy, with screenshots."*

People and scripts can use `appf` too: it is a normal command-line program, written in Rust.

### Install

Install the newest release with one command in a terminal. The same command updates it.

**Linux** (Debian 12 and newer)

```bash
mkdir -p ~/.local/bin && curl -fsSL https://github.com/gabepsilva/appf/releases/latest/download/appf-linux-$(uname -m).tar.gz | tar -xz -C ~/.local/bin appf
```

**macOS**

```bash
mkdir -p ~/.local/bin && curl -fsSL https://github.com/gabepsilva/appf/releases/latest/download/appf-macos-$(uname -m).tar.gz | tar -xz -C ~/.local/bin appf
```

**Windows** (Intel and AMD, in PowerShell)

```powershell
curl.exe -fsSL -o "$env:TEMP\appf.zip" https://github.com/gabepsilva/appf/releases/latest/download/appf-windows-x86_64.zip; tar.exe -xf "$env:TEMP\appf.zip" -C "$env:LOCALAPPDATA\Microsoft\WindowsApps" appf.exe
```

On Linux and macOS, `~/.local/bin` must be in your `PATH`. Version 0.1.0 has no file for Linux on ARM
and for a Mac with an Intel processor; the next version has both. On such a system, and on any other,
you can build it: install [Rust](https://rustup.rs), clone this repository and run `tools/install`.

Then sign in and look around:

```bash
appf --base-url https://appflowy.example.com login     # sign in once
appf workspaces                                        # see what you have
appf use "My Workspace"                                # pick your default
appf tree                                              # look around
```

<a id="sign-in"></a>

## 🔐 Authentication

Sign in once; `appf` keeps the session, never your password.

| You have | Use | |
|---|---|---|
| 🔑 An email and a password | `appf login` | [Password](#password) |
| 🏢 A company account (SAML single sign-on) | `appf login --sso` | [Single sign-on](#single-sign-on) |
| 🎟️ An access token | `appf login --token-file` | [Token](#token) |
| 🤖 A script or a CI job | environment variables | [No saved session](#environment) |

On a self-hosted server, add `--base-url https://appflowy.example.com` the first time.

<a id="password"></a>

### 🔑 Email and password

```bash
appf login                                              # asks for both
appf login --email user@example.com < password-file     # for scripts: the password on standard input
```

The password is never a command-line argument, so it stays out of the process list and the shell
history. On a terminal `login` asks for it. A script gives it on standard input, or sets
`APPFLOWY_PASSWORD`.

<a id="single-sign-on"></a>

### 🏢 Single sign-on, in the browser

```bash
appf login --sso --email user@example.com
```

The domain of your email address picks the identity provider. Your browser opens there, you sign in,
and the session is saved. The link is printed too.

```mermaid
sequenceDiagram
    participant appf
    participant Server as AppFlowy server
    participant Browser
    appf->>Server: who signs in for example.com?
    Server-->>appf: the address of the identity provider
    appf->>Browser: open it
    Browser->>Browser: you sign in
    Browser-->>appf: a one-time code, to 127.0.0.1
    appf->>Server: the code and its proof (PKCE)
    Server-->>appf: the session
```

> [!IMPORTANT]
> - The browser must be on the same machine as `appf`: it comes back to a port that `appf` listens
>   on at `127.0.0.1`, for five minutes. Over SSH, use a [token](#token).
> - The server must allow that return address: its `GOTRUE_URI_ALLOW_LIST` includes
>   `http://127.0.0.1:**`.
> - `--sso` works with SAML. Buttons such as "Continue with Google" are not supported.

<a id="token"></a>

### 🎟️ Token

```bash
appf login --token-file token.json     # or `-` to read standard input
```

Give the access token, or the JSON that the web app keeps under `token` in its local storage. This
is the way in where `--sso` cannot work.

<a id="environment"></a>

### 🤖 Environment variables

The session comes from the first of these that is set:

1. `APPFLOWY_ACCESS_TOKEN` (and optionally `APPFLOWY_REFRESH_TOKEN`);
2. `APPFLOWY_EMAIL` and `APPFLOWY_PASSWORD` (signs in for this one run, saves nothing);
3. the session saved by `appf login`.

The server address comes from `--base-url`, then `APPFLOWY_BASE_URL`, then the saved session.

### 👋 Check and leave

```bash
appf whoami
appf logout      # ends the session on the server too
```

### 🛡️ What happens to your session

- 💾 `login` saves tokens only, in `credentials.json` in the configuration folder, readable by you
  alone (mode 600). `appf` makes the folder with mode 700. When the server gives new tokens during a
  command, the saved session is updated.
- 🚫 `appf` does not use a `credentials.json` that other users can read or write, or that is a
  symbolic link. It prints a warning that says how to fix the file.
- 📍 The saved session is sent only to the server it was made at. With another server address,
  `appf` says that you are not signed in there; `appf --base-url <URL> login` signs in at that
  server and replaces the saved session. `appf logout` ends the saved session at its own server.
- 🔒 The server address must start with `https://`. Plain `http://` works for a server on this
  machine (`localhost`, `127.0.0.1`, `::1`); for any other host, pass `--allow-http`.
- ↩️ `appf` does not follow redirects. Give the final address of the server.

The configuration folder is `APPF_CONFIG_DIR`, else `$XDG_CONFIG_HOME/appf`, else `~/.config/appf`.

<a id="workspaces"></a>

## 🧭 Workspaces and paths

```bash
appf workspaces              # * marks the default
appf use "My Workspace"      # save the default
appf -w Other ls             # another workspace for one command
appf workspace rename "Team" # rename the default workspace, or the one -w names
```

<a id="account"></a>

### 👤 Account

```bash
appf account                                           # name, email and the Account & App settings
appf account set --date-format iso --time-format 24 --start-week-on monday
appf account set --language fr-FR --timezone Europe/Paris --name "Ada"
```

Settings left out stay as they are. `appf account set --help` lists the values. A setting the account
never set reads as the web app's default: Month/Day/Year, 12 hour, Sunday. The web app's
Profile > Display name is the name in one workspace; `--name` is the name of the account.

```bash
appf profile                                           # Settings > Profile of this workspace
appf profile set --name "Ada" --about "Tester" --banner light-green
appf profile set --banner-url https://example.com/wide.png --about ""   # an empty About me removes it
appf profile set --avatar 🦊                            # or --avatar-file me.png to upload one
appf profile set --remove-avatar                       # the first letter of the name shows again
appf profile set --banner-file wide.png                # a Custom Image, uploaded
```

`profile` is per workspace (`-w` picks another). What is left out stays as it is. `--banner` takes the
eight Wallpapers: purple, blue, yellow, pink, light-purple, light-green, light-yellow, light-pink.
`--avatar-file` and `--banner-file` upload the image to the file storage of the workspace, as Edit
Avatar > Upload and Custom Image > Upload do. `--remove-avatar` does what Edit Avatar > Remove does. The
banner has no Remove in the web app: `--banner purple` picks its Default wallpaper, and the Custom Image
stays in its slot, as in the web app.

A page is named by a PATH: `Space/Page/Sub`. Each part is a name (case does not matter) or a view
id. A view id alone also works. When a name matches twice, the error lists the ids to pick from.

The `doc` commands also take `row:<ROW_ID>`: the body of a database row, the page you see when you
open the row. `appf db rows <DATABASE>` lists the row ids. A row that has no body yet gets one on
the first write.

<a id="commands"></a>

## 🧰 Commands

| Command | What it does | Details |
|---|---|---|
| `login`, `logout`, `whoami` | The session. | [Authentication](#sign-in) |
| `use`, `workspaces`, `workspace rename` | The default workspace; rename a workspace. | [Workspaces](#workspaces) |
| `profile`, `profile set` | Your profile in the workspace: display name, About me, avatar, banner. | [Account](#account) |
| `account`, `account set` | The name of the account and the settings of Account & App: date and time format, first day of the week, language, time zone. | [Account](#account) |
| `health` | Checks that the server answers and shows its version. | |
| `ls`, `tree`, `search` | Look at the page tree; full-text search. | [folder](crates/appf-folder/COMMANDS.md) |
| `page create/info/rename/move/trash/restore/delete/duplicate` | Work on pages. | [folder](crates/appf-folder/COMMANDS.md) |
| `page icon/cover` | Set or remove the icon of a page (an emoji, an icon, an image) and its cover (a colour, a gradient, an image). | [folder](crates/appf-folder/COMMANDS.md) |
| `page recent` | The recent pages of the Search window. | [folder](crates/appf-folder/COMMANDS.md) |
| `page favorite/unfavorite/favorites` | Add a page to the Favorites of the sidebar, take it out, list them. | [folder](crates/appf-folder/COMMANDS.md) |
| `page lock/unlock/width` | Lock a page so that its text cannot change; set its Document width. | [folder](crates/appf-folder/COMMANDS.md) |
| `page history/restore-version` | List the saved versions of a page, show one, bring the page back to one. | [folder](crates/appf-folder/COMMANDS.md) |
| `page publish/unpublish/published` | Publish a page to the web and print its public address; its name, comments and "duplicate as template"; list the published pages. | [share](crates/appf-share/COMMANDS.md) |
| `site`, `site namespace/homepage` | The namespace of the published pages and the homepage of the site. | [share](crates/appf-share/COMMANDS.md) |
| `page share list/add/rm/link` | Who can open a page: share it with people or groups at an access level, change or take it away, copy its link. | [share](crates/appf-share/COMMANDS.md) |
| `members list/invite/role/rm/link` | The members of the workspace and their role; invite by email or by link. | [share](crates/appf-share/COMMANDS.md) |
| `groups list/create/rename/delete/members/add/rm` | The groups of the workspace and the members in them. | [share](crates/appf-share/COMMANDS.md) |
| `access request/list/approve` | Ask for access to a page; list and approve the requests sent to you. | [share](crates/appf-share/COMMANDS.md) |
| `inbox`, `inbox read/archive` | The notifications of the bell: list them, mark them as read, archive them. | [share](crates/appf-share/COMMANDS.md) |
| `trash list`, `space list` | Read only. | [folder](crates/appf-folder/COMMANDS.md) |
| `space create/rename/duplicate/delete/access` | Create a public, custom or private space, rename or copy one, move one to the trash, change its access. | [folder](crates/appf-folder/COMMANDS.md) |
| `space icon/color` | Set the icon of a space and the colour behind it. | [folder](crates/appf-folder/COMMANDS.md) |
| `space group list/add/rm` | The groups of a space with custom access, and their role. | [share](crates/appf-share/COMMANDS.md) |
| `doc get/blocks/append/rm-block` | Read and change a document. `doc append` takes the text as an argument, from a file or from standard input. `doc blocks --all` lists nested blocks too; with `--json` it shows the marks and colours of the text. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc set-text`, `doc move-block` | Change the text of one block (and the tick of a to-do); move a block with the blocks inside it. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc text-color`, `doc text-background`, `doc block-background`, `doc callout-text-color`, `doc callout-icon`, `doc font`, `doc align` | Colour text or its background, give a block a background colour, give a callout its text colour or another icon, set the font of text, align a line: the web app's colour names. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc duplicate`, `doc turn-into`, `doc link` | Copy one block below itself; turn a block of text into another kind; print the link to a block. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc table`, `doc toggle`, `doc columns` | Set the header row and column, the colours and the column widths of a table; fold or unfold a toggle; add a column to a columns block and set the widths of its columns. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc video`, `doc image`, `doc image-width` | Add a video or image block, from a link or an uploaded file; set the width of an image on the page. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc comment list/add/reply/resolve/delete` | Comments on a piece of text of a page, as the web app's Comments panel. | [doc](crates/appf-doc/COMMANDS.md) |
| `doc add <KIND>` | Add a block of the kind a "/" menu item of the apps makes (50 kinds). A table takes a Markdown table or a size; columns take text per column. | [doc](crates/appf-doc/COMMANDS.md), [kinds](crates/appf-doc/SLASH.md) |
| `note list/search/get/add/set/rm` | The quick notes of the pen button in the sidebar, as Markdown; search them. | [doc](crates/appf-doc/COMMANDS.md) |
| `save` | Make a new page from Markdown. | [doc](crates/appf-doc/COMMANDS.md) |
| `db list/fields/rows` | Read databases. `db rows` filters, sorts and searches, and shows formulas, rollups and linked titles. | [db](crates/appf-db/COMMANDS.md) |
| `db row get/add/upsert/set/rm/move/duplicate/icon/cover/favorite` | Change rows: their cells, their place in a view, their icon and cover; copy them; add them to the Favorites. | [db](crates/appf-db/COMMANDS.md) |
| `db template list/add/duplicate/rename/default/rm` | The row templates of a database: make one with its cells, copy it, rename it, set the default one, delete one; `db row add --template` starts a row from one. | [db](crates/appf-db/COMMANDS.md) |
| `db row comment list/add/reply/resolve/edit/react/file/delete` | The comments of a row, with mentions and files, as the web app shows them when the row is open. | [db](crates/appf-db/COMMANDS.md) |
| `db field add/set/type/rename/duplicate/clear/hide/show/rm`, `db field option add/list/move/rename/color/rm` | Make and change fields of every type, their formulas and formats, and the options of a select field: their order, names and colours; empty all cells of a field. | [db](crates/appf-db/COMMANDS.md) |
| `db filter add/list/rm`, `db sort add/list/rm` | The saved filters and sorts of a view. | [db](crates/appf-db/COMMANDS.md) |
| `db form list/require/optional` | Which questions of a form need an answer. | [db](crates/appf-db/COMMANDS.md) |
| `db view list/add/rename/duplicate/move/rm` | The views of a database, as the tabs above it: add a grid, board, calendar, timeline, dashboard, chart, form, list, gallery or feed. | [db](crates/appf-db/COMMANDS.md) |
| `db view group`, `db view dates` | The field a board, grid, list, gallery or timeline is grouped by and the groups it hides; the date fields of a calendar or a timeline. | [db](crates/appf-db/COMMANDS.md) |
| `db view column move/rename/rm` | Move a column of one board, rename it, or delete it with the rows of its cards, as dragging a column and its menu do. | [db](crates/appf-db/COMMANDS.md) |
| `db view fields`, `db view calc`, `db field move/width/wrap` | The columns of a view: their order, width and text wrap, and the calculation at the foot of a grid. | [db](crates/appf-db/COMMANDS.md) |
| `db view layout`, `db view calendar`, `db view timeline` | The layout of a view; the first day of the week and the range of a calendar; the zoom, table, progress and dependencies of a timeline. | [db](crates/appf-db/COMMANDS.md) |
| `file upload/ls/url/download/info/rm/usage` | File storage. `file ls <PAGE>` lists the stored files of a page with their ids. | [file](crates/appf-file/COMMANDS.md) |
| `export`, `import` | Markdown out and in, whole trees; a CSV file in as a new grid; an HTML, Word or PDF file in as a page; a Notion or Confluence export in as pages; `export --format pdf` makes the PDF of a page or a database view. | [sync](crates/appf-sync/COMMANDS.md) |

`appf <command> --help` shows the arguments of each command.

### ⚙️ Options for every command

| Option | Effect |
|---|---|
| `--json` | Print raw JSON, not the summary for people. Errors are JSON too. |
| `-w, --workspace <NAME_OR_ID>` | The workspace for this one command. |
| `--base-url <URL>` | The server address. |
| `--allow-http` | Accept a plain `http://` server address for a host that is not this machine. |

A command that fails exits with a code other than 0 and prints `error: ...` on standard error.

When the server answers a read with "busy" (code 1079, for example "permission resolver is busy"
right after a change of access), appf sends the read again up to three times, about 2 seconds in all,
and then fails with the server's message. A write that gets this answer is not sent again.
When the server answers a read with "retry later" (code -5, for example "snapshot requested, retry
later" after many changes to a row), appf sends the read again up to four times, about 7.5 seconds in
all, and then fails with the server's message. This covers the batch read of database rows too, which
appf sends as a POST but which changes nothing. A write is not sent again.
After many writes, AppFlowy Cloud 0.22.6 can give this answer for minutes when it is asked for one row
of a database alone, while it reads the same row at once together with another row, or as the collab
of the row. So when the read of one row still gets this answer after those tries, appf asks for the row
together with another row of the database, and a row the batch read refuses is read as its own collab.
A database with one row has no other row to ask with: there the command fails with the server's message.

When the server refuses a change to a page or a row because someone else wrote to it at the same
moment ("document version fence changed before append", code -5), appf reads it again and sends only
its own change once more, up to three times. Nothing is written twice and the other change stays.
If the page got another version meanwhile, or the server keeps refusing, appf stops and says that
someone else changed it at the same time; nothing was written, and the command can be run again.

## 📚 Examples

### 🏡 A report like the one at the top

```bash
appf page create Team "Checkout redesign"
appf page icon "Team/Checkout redesign" 🛍️
appf page cover "Team/Checkout redesign" --file cover.png
appf doc add "Team/Checkout redesign" callout "**Ready for your review.**" --icon ✅
appf doc image "Team/Checkout redesign" --file after.png
appf doc video "Team/Checkout redesign" --file demo.mp4
appf doc add "Team/Checkout redesign" pdf --file test-report.pdf
```

### 🔎 Look around and read

```bash
appf tree General --depth 2
appf search "release" --limit 5
appf doc get General/Notes/Meeting
appf db list
appf db fields QA/Bugs
appf db rows QA/Bugs --limit 20
appf db rows QA/Bugs --filter 'Status is Open' --sort 'Found desc'
appf db rows QA/Bugs --json | jq -r '.[] | [.cells.Title, .cells.Status] | @tsv'
```

### ✍️ Write

```bash
echo "- one more point" | appf doc append General/Notes/Meeting
appf doc video General/Notes/Meeting --file demo.mp4 --name "Demo"
appf doc blocks General/Notes/Meeting --all                       # block ids, nested ones too
appf doc set-text General/Notes/Meeting 469va5cpHK 'The **new** first line'
appf doc move-block General/Notes/Meeting 469va5cpHK --top
appf doc text-color General/Notes/Meeting 469va5cpHK rose --match 'urgent'
appf doc turn-into General/Notes/Meeting 469va5cpHK heading2
printf '| Step | Done |\n|---|---|\n| Build | yes |\n' | appf doc add General/Notes/Meeting table -
appf doc add General/Notes/Meeting columns --text 'Left' --text 'Right'
appf db row add QA/Bugs --cell 'Title=Crash on start' --cell 'Done=false'
appf db row upsert QA/Bugs --key crash-on-start --cell 'Title=Crash on start'
appf db field rename QA/Bugs note Remarks
appf db field add QA/Orders Total --type formula --formula 'prop("Price") * prop("Amount")'
appf doc video row:a0000008-0000-4000-8000-000000000008 --file run.mp4   # into the row's body
appf export General -o ./general-backup
```

<a id="for-ai-agents"></a>

## 🧠 For AI agents: the skill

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
| [database.md](skills/appf/database.md) | Rows, cells, filters, sorts, fields, formulas and select options. |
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

## 🛠️ Development

Run cargo through `tools/cargo`. It caps the number of build jobs and keeps temporary build files
inside `target/`.

```bash
tools/install                           # release build, installed as ~/.local/bin/appf
tools/install /some/dir                 # ... or into another folder
tools/install --skill                   # ... and link the skill for AI agents
tools/cargo build --release -p appf     # only build: the binary is target/release/appf
tools/cargo test --workspace            # offline tests, no server needed
e2e/run                                 # e2e tests of target/debug/appf; needs Docker
e2e/compare                             # compares target/debug/appf with the web app; see below
tools/cargo fmt --all                   # the standard format
tools/cargo clippy --workspace --all-targets
tools/check-no-comments                 # no comments in Rust code
```

Every pull request to `main` starts `.github/workflows/pull-request.yml`, on Linux only. It runs these
checks with the offline tests, scans the dependencies with the rules in `deny.toml`, and looks for
secrets in every commit. `rust-toolchain.toml` sets the Rust version. The e2e tests do not run in
GitHub Actions: run them on your own computer.

`e2e/run` starts an AppFlowy server in containers, runs the test cases of `e2e/cases.py` against it,
and deletes the server with its data, also when a test fails. A case fails the run when its result is
worse than its expected result. The container versions are fixed in `e2e/compose.yml`;
`e2e/run --newest` takes the newest AppFlowy.

`e2e/compare` makes the same things twice on such a server: with `appf`, and with the "/" menu of the
AppFlowy web app in a browser. It compares the stored data and the pictures of both pages, pixel by
pixel. `e2e/pairs.py` names each known difference with its reason; any other difference fails the run.
The pictures and `report.md` go to `target/compare`. It needs Docker, the packages in
`e2e/requirements.txt`, and Chromium:

```bash
python3 -m venv target/python
target/python/bin/pip install --require-hashes -r e2e/requirements.txt
target/python/bin/playwright install --only-shell chromium
target/python/bin/python e2e/compare
```

The same workflow builds the Linux file of the pull request, to test the change before it is merged.
Every push adds a comment to the pull request, with the link to the file
`appf-linux-x86_64-pr-NUMBER-COMMIT` and the commands that download it in a terminal. It is the program
itself, not an archive, so `gh run download` cannot take it. GitHub keeps it for 30 days and asks you to
sign in. A pull request from a fork gets no comment: open its checks, then "Pull request", then
"Artifacts".

Every merge into `main` makes a release candidate with `.github/workflows/release-candidate.yml`. It
tags the code with the date, such as `v2026.12.14-rc.1` (`rc.2` is the second one of that day), builds
the two Linux files below without a cache, starts each one, and publishes them with their checksums as a
pre-release. The notes of the pre-release list the pull requests merged since the one before. The
install commands above keep taking the newest final release, never a candidate. Candidates have no
files for macOS and Windows for now; the final release 0.1.0 has them.

`appf --version` shows which build it is: `appf 0.1.1 (pr-12 4a436f66a)` for a pull request,
`appf 0.1.1 (2026.12.14-rc.1 4a436f66a)` for a candidate, and only the commit for a binary that
`tools/install` built.

| File | For |
|---|---|
| `appf-linux-x86_64.tar.gz` | Linux on Intel and AMD, Debian 12 and newer |
| `appf-linux-aarch64.tar.gz` | Linux on ARM, Debian 12 and newer |
| `appf-macos-arm64.tar.gz` | Mac with Apple silicon (M1 and newer) |
| `appf-macos-x86_64.tar.gz` | Mac with an Intel processor |
| `appf-windows-x86_64.zip` | Windows on Intel and AMD |

| Crate | Job |
|---|---|
| `appf` | The binary: the command line and the session commands. |
| `appf-core` | HTTP client, session, configuration, path lookup, Yjs and Markdown code. |
| `appf-folder` | Pages, tree, search, trash list. |
| `appf-doc` | Document reading and editing, video and image blocks. |
| `appf-db` | Databases: rows, cells, fields, filters, sorts, form questions. |
| `appf-formula` | The formula language of databases: reads, checks and works out an expression. |
| `appf-file` | File storage. |
| `appf-sync` | Markdown export and import. |
| `appf-share` | Publishing to the web, sharing a page with people and groups, workspace members and groups, access requests, the notification inbox. |

Each command crate exposes `Cmd` (a `clap` sub-command set) and `run(ctx, cmd)`.

## 🚧 Not tested

Very large workspaces. Calendars were tried from the command line only, not seen in the web app. macOS
was tried on one Apple silicon Mac. Windows was tried on one machine, with Windows 11 and PowerShell 5.1.
Single sign-on was not tried on Windows.

`appf` itself says what it cannot do or keep, at the moment it matters. `appf export --help` lists
what Markdown cannot hold; read it before you use an export as a backup.

## 🙏 Credits

`appf` is a fast rewrite based on two open-source projects:

- `weironz/appflowy_mcp` (Apache-2.0): the HTTP client, the Yjs document code and the Markdown
  code are copied from it. Its MCP server part is not here.
- `Cosmin-DB/appflowy-mcp-toolkit` (MIT): command ideas and request shapes.

## 📄 License

[Apache-2.0](LICENSE)
