# The "/" menu of the AppFlowy apps and `appf doc add`

This table lists every item of the slash menu of the AppFlowy desktop app and web app, the block
each item makes, and whether `appf doc add` makes it.

Sources:

- desktop app: `frontend/appflowy_flutter/lib/plugins/document/presentation/editor_plugins`
  (`slash_menu/` and the block folders) of `AppFlowy-IO/AppFlowy`;
- web app: `src/components/editor` and `src/application` of `AppFlowy-IO/AppFlowy-Web`
  (`SlashPanel.tsx`, `createBlock`);
- real documents on an AppFlowy Cloud 0.22.6 server, read with `appf doc get --format json`.

The web app clone is newer than server 0.22.6, so it has items that this server may not know.

## How a block is stored

A block is a map `{id, ty, parent, children, data, external_id, external_type}`:

- `data` is a JSON text;
- `children` is a key into `meta.children_map`, the list of child block ids;
- a block with text has `external_type: "text"`, and `external_id` is a key into `meta.text_map`.
  The text is a list of pieces, each with optional attributes (`bold`, `href`, `mention`, ...).

`appf doc add` does as the web app does: the block id is also the `children` key and, for a block
with text, the `external_id`. A block without text has `external_id` and `external_type` null.
Block ids are 10 hex characters (desktop: 10 nanoid characters, web: 8).

## Text blocks

All of these hold text and have no children when new.

| Desktop item | Web item | `ty` | `data` written by `appf` | `doc add` kind |
|---|---|---|---|---|
| Text | Text | `paragraph` | `{}` | `text` |
| Heading 1, 2, 3 | Heading 1, 2, 3 | `heading` | `{"level": 1}` | `heading1`, `heading2`, `heading3` |
| Bulleted list | Bulleted list | `bulleted_list` | `{}` | `bulleted-list` |
| Numbered list | Numbered list | `numbered_list` | `{}` | `numbered-list` |
| To-do list | To-do list | `todo_list` | `{"checked": false}` | `todo` (`--checked`) |
| Toggle list | Toggle list | `toggle_list` | `{"collapsed": false}` | `toggle-list` |
| Toggle heading 1, 2, 3 | Toggle heading 1, 2, 3 | `toggle_list` | `{"collapsed": false, "level": 1}` | `toggle-heading1`, `-2`, `-3` |
| Quote | Quote | `quote` | `{}` | `quote` |
| Callout | Callout | `callout` | `{"icon": "📌", "icon_type": "emoji"}` | `callout` (`--icon`) |
| Code block | Code | `code` | `{}` or `{"language": "rust"}` | `code` (`--language`, `--file`, `-`) |
| (none) | Mermaid | `code` | `{"language": "mermaid"}` | `mermaid` |

Where the apps differ from each other, and what `appf` does:

- **To-do list.** Desktop writes `{"checked": false}`, web writes `{}`. `appf` writes `checked`.
- **Callout.** Desktop writes `{"icon": "📌", "icon_type": "emoji", "bgColor": "0x00000000"}`. Web
  writes an icon from its own icon set: `{"icon": "{\"groupName\":...}", "icon_type": "icon",
  "version": 1}`. `appf` writes the desktop emoji form without `bgColor`, so each app uses its own
  default colour.
- **Code.** Desktop writes `{"language": null}`, web writes `{}`. `appf` writes `{}` when no
  language is given. The text of a code block is stored as it is: no Markdown marks are read.
- **Mermaid.** A web-only item: a code block with the language `mermaid`. With no text, `appf`
  writes the web app's sample (`graph TD` and one arrow).

## Blocks without text

| Desktop item | Web item | `ty` | `data` written by `appf` | Children | `doc add` kind |
|---|---|---|---|---|---|
| Divider | Divider | `divider` | `{}` | none | `divider` |
| Math equation | Math equation | `math_equation` | `{"formula": "E = mc^2"}` | none | `math` (`--formula` or TEXT) |
| Image | Image | `image` | `{"url": "...", "caption": "", "align": "center", "image_type": 2}`; an uploaded file also gets `"width": 320` | none | `image` (same code as `doc image`) |
| (none) | Video | `video` | `{"url": "...", "name": "...", "url_type": "network", "video_type": 2, ...}` | none | `video` (same code as `doc video`) |
| File | File | `file` | `{"url": "...", "name": "a.pdf", "uploaded_at": 1700000000000, "url_type": 1}` | none | `file` (`--url` or `--file`, `--name`) |
| (none) | Bookmark | `link_preview` | `{"url": "...", "preview_type": "bookmark"}` | none | `bookmark` |
| (paste a link, "Embed") | Embed | `link_preview` | `{"url": "...", "preview_type": "embed"}` | none | `embed` |
| Photo gallery | Photo gallery | `multi_image` | `{"images": [{"url": "...", "type": 2}], "layout": 0}` | none | `gallery` (`--url`, `--file`, many) |
| Outline | Outline | `outline` | `{}` | none | `outline` |
| 2, 3, 4 Columns | (none) | `simple_columns` | `{}` | `simple_column` `{"ratio": 0.5}`, each with one empty `paragraph`, or with the blocks of its `--text` | `columns` (`--count 2..4`, `--text` once per column) |
| Table | Table | `simple_table` | `{}`; from Markdown `{"enable_header_row": true}` | `simple_table_row` `{}` → `simple_table_cell` `{}` → one `paragraph` | `table` (`--rows`, `--cols`; or a Markdown table as TEXT, `--file`, `-`) |
| Sub page | Sub page | `sub_page` | `{"view_id": "<new page>"}` | none | `sub-page` (TEXT or `--name`) |

Notes:

- **Image.** `image_type` (and the gallery's `type`): 1 is a file in AppFlowy's storage, 2 is a
  link on the web (0 is a file on the local disk, which `appf` never writes). The web menu item
  writes `"align": "center"`, and so does `appf`. Both apps show an image without `width` at the
  full text width (web: `ImageRender.tsx`, `width || '100%'`), so a small picture is stretched.
  For an uploaded PNG, JPEG, GIF or WebP file `appf` reads the width from the file and writes it
  as `width`, in pixels; the apps shrink it to the text width when it is wider. An image from a
  link gets no `width`: `appf` does not download it. `appf` does not write `height`.
- **File.** `url_type`: 1 is a link, 2 is a file in AppFlowy's storage. `uploaded_at` is in
  milliseconds. The name is `--name`, else the file name, else the last part of the link.
- **Link preview.** The desktop app makes `{"url"}` alone for a pasted link shown as a bookmark,
  and adds `"preview_type": "embed"` for an embed. The web app always writes `preview_type`.
- **Photo gallery.** `layout` 0 is the image browser, 1 is the grid.
- **Outline.** The apps can also store `depth`. `appf` does not set it.
- **Columns.** The desktop menu has 2, 3 and 4 columns. The `ratio` of each column is 1 divided by
  the number of columns. Only the blocks inside a column have text. The web app has no menu item
  for columns, but it shows them (`Element.tsx`: `simple_columns` is a row, each `simple_column`
  grows by its `ratio`). `--text` is read as Markdown, so one column can hold several blocks. A
  column must hold at least one block: the web app deletes a column when its last block goes.
- **Table.** The apps' menu item makes 2 rows by 2 columns; so does `appf` by default. The desktop
  app also writes `enable_header_row`, `enable_header_column` and five null fields
  (`column_colors`, `row_colors`, `column_aligns`, `row_aligns`, `column_widths`). The web app
  writes `{}` (`createSimpleTable` in `simple-table-operations.ts`), and so does `appf`. Table,
  rows and cells have no text; each cell holds one `paragraph` with the cell's text.
- **Table from Markdown.** The table gets `{"enable_header_row": true}`, as the desktop app's
  Markdown import writes; the web app then shows the first row as a header (`SimpleTable.tsx`).
  `appf` writes no `column_widths`: both apps use 160 for a column without a width. The older
  table kind (`table` with `table/cell` blocks) is still shown by the apps, but no menu makes it
  any more, and `appf` does not make it.
- **Empty first paragraph.** On an empty paragraph, the apps' menu puts the new block in its
  place. `appf` does the same in one case: the page holds nothing but one empty paragraph, which
  is how a new page and a new row body start.
- **Sub page.** `appf` first creates the page under the document (the page API), then adds the
  block that points at it. The web app creates the page without a name; so does `appf` when no name
  is given.

## Items inside a line of text

These items put one character with attributes into the text of the current block. `appf` makes a
new `paragraph` (`data` `{}`): the given TEXT, then that one character.

| Desktop item | Web item | Attributes on the character | `doc add` kind |
|---|---|---|---|
| Link to page | Link to page | `{"mention": {"type": "page", "page_id": "<view id>"}}` | `page-link` (`--page`) |
| Date or reminder | Date or reminder | `{"mention": {"type": "date", "date": "2026-01-02T00:00:00.000", "include_time": false}}` | `date` (`--date`) |
| (none) | Inline equation | `{"formula": "a^2"}` | `inline-math` (`--formula`) |
| Emoji | Emoji | none: the emoji is plain text | not a kind: write the emoji in TEXT |

- The character is `$`, as in the desktop app. The web app uses `@` for mentions.
- **Date.** The desktop app stores the local time without a zone (`2026-01-02T15:30:00.000`); the
  web app stores UTC with a `Z`. `appf` stores the date as given: `YYYY-MM-DD` gives midnight and
  `include_time: false`; `YYYY-MM-DDTHH:MM` gives `include_time: true`; a final `Z` is kept. With
  no `--date`, it is today's local date.
- A reminder also stores `reminder_id` and `reminder_option` and belongs to a user's reminder list.
  `appf` does not make reminders.

## Databases

| Desktop item | Web item | `ty` | `data` written by `appf` | `doc add` kind |
|---|---|---|---|---|
| Grid | Grid | `grid` | `{"parent_id": "<document>", "view_id": "<view>", "view_ids": ["<view>"], "database_id": "<database>"}` | `grid` |
| Kanban | Kanban | `board` | the same keys | `board` |
| Calendar | Calendar | `calendar` | the same keys | `calendar` |
| Linked Grid | Linked Grid | `grid` | the same keys, `view_id` is a new view of an existing database | `linked-grid --db` |
| Linked Kanban | Linked Kanban | `board` | the same | `linked-board --db` |
| Linked Calendar | Linked Calendar | `calendar` | the same | `linked-calendar --db` |

- The desktop app writes `{"parent_id", "view_id"}`. The web app adds `view_ids` and `database_id`.
  `appf` writes all four (and leaves `database_id` out only when the server did not give it).
- **New database.** `appf` creates a page of the wanted layout under the document. Server 0.22.6
  answers with a container page (it carries the name) and one view inside it ("Grid", "Board" or
  "Calendar"); the block points at that view. With no name, the server names the page
  "New database".
- **Linked database.** `appf` does as the web app does: it asks the server for a new view of the
  database under the document (`embedded: true`), named "View of NAME" unless `--name` is given.
  The desktop app creates the linked view under the source database and sets `parent_id` to the
  source view. `--db` takes the path or view id of a database page or view, or a database id.

## Not supported

| Item | App | Why |
|---|---|---|
| Continue writing, AI writer, Ask AI anything | both | AI items: not wanted in the command line. |
| Emoji | both | Not a block: write the emoji in TEXT. |
| Date **reminder** | both | A reminder also lives in the user's reminder list, outside the document. `date` makes the date only. |
| AI meeting notes (`ai_meeting`) | web | AI item. |
| Audio (`audio`), PDF Embed (`pdf`), Google Drive (`google_drive`) | web | Web-only blocks; no such block was found in a real document on server 0.22.6 to check against. A PDF or audio file can go in as a `file` block. |
| Timeline, Dashboard, List, Gallery (database), Feed, Chart, and their linked forms | web | Database layouts of the newer web app; not tried on server 0.22.6. |
| Outline `depth`, image height and alignment other than centre, table header column, column widths and colours, callout colour | both | Settings changed after the block exists, not by the menu item. |
