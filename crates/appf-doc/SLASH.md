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
| Toggle list | Toggle list | `toggle_list` | `{"collapsed": false}`; with `--collapsed` `true` | `toggle-list` |
| Toggle heading 1, 2, 3 | Toggle heading 1, 2, 3 | `toggle_list` | `{"collapsed": false, "level": 1}`; with `--collapsed` `true` | `toggle-heading1`, `-2`, `-3` |
| Quote | Quote | `quote` | `{}` | `quote` |
| Callout | Callout | `callout` | `{"icon": "📌", "icon_type": "emoji"}`; an icon of the Icon tab: `{"icon": "{\"groupName\":...}", "icon_type": "icon", "version": 1}` | `callout` (`--icon`, `--color`) |
| Code block | Code | `code` | `{}` or `{"language": "rust"}` | `code` (`--language`, `--file`, `-`) |
| (none) | Mermaid | `code` | `{"language": "mermaid"}` | `mermaid` |

Where the apps differ from each other, and what `appf` does:

- **To-do list.** Desktop writes `{"checked": false}`, web writes `{}`. `appf` writes `checked`.
- **Callout.** Desktop writes `{"icon": "📌", "icon_type": "emoji", "bgColor": "0x00000000"}`. Web
  writes an icon from its own icon set: `{"icon": "{\"groupName\":...}", "icon_type": "icon",
  "version": 1}`. `appf` writes the desktop emoji form without `bgColor`, so each app uses its own
  default colour, and the web form for `--icon GROUP/NAME`. `doc callout-icon` changes the icon.
- **Code.** Desktop writes `{"language": null}`, web writes `{}`. `appf` writes `{}` when no
  language is given. The text of a code block is stored as it is: no Markdown marks are read.
- **Mermaid.** A web-only item: a code block with the language `mermaid`. With no text, `appf`
  writes the web app's sample (`graph TD` and one arrow).

## Blocks without text

| Desktop item | Web item | `ty` | `data` written by `appf` | Children | `doc add` kind |
|---|---|---|---|---|---|
| Divider | Divider | `divider` | `{}` | none | `divider` |
| Math equation | Math equation | `math_equation` | `{"formula": "E = mc^2"}` | none | `math` (`--formula` or TEXT) |
| Image | Image | `image` | `{"url": "...", "align": "center", "image_type": 2}`; with `--width 320` also `"width": 320` | none | `image` (`--url` or `--file`, `--width`; same code as `doc image`) |
| (none) | Video | `video` | `{"url": "...", "name": "...", "url_type": "network", "video_type": 2, ...}` | none | `video` (same code as `doc video`) |
| (none) | Audio | `audio` | `{"url": "...", "name": "a.mp3", "uploaded_at": 1700000000000, "url_type": "network", "retry_local_url": "", "pending_upload_id": "", "upload_error": false, "upload_error_code": null}`; uploaded: `"url_type": "cloud"` | none | `audio` (`--url` or `--file`, `--name`) |
| File | File | `file` | `{"url": "...", "name": "a.pdf", "uploaded_at": 1700000000000, "url_type": 1}` | none | `file` (`--url` or `--file`, `--name`) |
| (none) | PDF Embed | `pdf` | `{"url": "...", "name": "a.pdf", "uploaded_at": 1700000000000, "url_type": "network", "retry_local_url": "", "pending_upload_id": "", "needPassword": false, "upload_error": false}`; uploaded: `"url_type": "cloud"`, without the last two | none | `pdf` (`--url` or `--file`, `--name`) |
| (none) | Bookmark | `link_preview` | `{"url": "...", "preview_type": "bookmark"}` | none | `bookmark` |
| (paste a link, "Embed") | Embed | `link_preview` | `{"url": "...", "preview_type": "embed"}` | none | `embed` |
| Photo gallery | Photo gallery | `multi_image` | `{"images": [{"url": "...", "type": 2}], "layout": 0}` | none | `gallery` (`--url`, `--file`, many) |
| Outline | Outline | `outline` | `{}` | none | `outline` |
| 2, 3, 4 Columns | (none) | `simple_columns` | `{}` | `simple_column` `{"ratio": 0.5}`, each with one empty `paragraph`, or with the blocks of its `--text` | `columns` (`--count 2..10`, `--text` once per column) |
| Table | Table | `simple_table` | `{}`; from Markdown `{"enable_header_row": true}` | `simple_table_row` `{}` → `simple_table_cell` `{}` → one `paragraph` | `table` (`--rows`, `--cols`; or a Markdown table as TEXT, `--file`, `-`) |
| Sub page | Sub page | `sub_page` | `{"view_id": "<new page>"}` | none | `sub-page` (TEXT or `--name`) |

Notes:

- **Empty image, video, audio, file and PDF.** Without `--url` and `--file`, `appf` writes what the web
  app's menu writes before a file is picked: `{"url": "", "align": "center"}` for an image and a
  video, `{"url": "", "url_type": "network"}` for audio, `{}` for a file and a PDF. A photo gallery
  needs at least one image.
- **Image.** `image_type` (and the gallery's `type`): 1 is a file in AppFlowy's storage, 2 is a
  link on the web (0 is a file on the local disk, which `appf` never writes). The web menu item
  writes `"align": "center"`, and so does `appf`. Both apps show an image without `width` at the
  full text width (web: `ImageRender.tsx`, `width || '100%'`), so a small picture is stretched.
  The web app stores no `width` for a new image, and neither does `appf` without `--width`. With it
  `appf` writes `width` as a number, in pixels; the apps shrink the image to the text width when it
  is wider. `appf` does not write `height`.
- **File.** `url_type`: 1 is a link, 2 is a file in AppFlowy's storage. `uploaded_at` is in
  milliseconds. The name is `--name`, else the file name, else the last part of the link.
- **Link preview.** The desktop app makes `{"url"}` alone for a pasted link shown as a bookmark,
  and adds `"preview_type": "embed"` for an embed. The web app always writes `preview_type`.
- **Photo gallery.** `layout` 0 is the image browser, 1 is the grid.
- **Outline.** The apps can also store `depth`. `appf` does not set it.
- **Columns.** The desktop menu has 2, 3 and 4 columns, and dragging a block beside a column adds one
  more; `appf` makes up to 10. The `ratio` of each column is 1 divided by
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
  place. `appf` does the same in one case: the page holds nothing but the empty paragraph a
  new page and a new row body start with. Its id comes from the id of the document, so an empty line
  added on purpose is another one and stays. `--keep-empty-start` keeps that paragraph.
- **Sub page.** `appf` first creates the page under the document (the page API), then adds the
  block that points at it. The web app creates the page without a name; so does `appf` when no name
  is given.

## Items inside a line of text

These items put one character with attributes into the text of the current block. `appf` makes a
new `paragraph` (`data` `{}`): the given TEXT, then that one character.

| Desktop item | Web item | Attributes on the character | `doc add` kind |
|---|---|---|---|
| Link to page | Link to page | `{"mention": {"type": "page", "page_id": "<view id>"}}` | `page-link` (`--page`) |
| Date or reminder | Date or reminder | `{"mention": {"type": "date", "date": "2026-01-02T00:00:00.000", "include_time": false}}`, with a reminder also `"reminder_id"` and `"reminder_option"` | `date` (`--date`, `--reminder`) |
| (none) | Inline equation | `{"formula": "a^2"}` | `inline-math` (`--formula`) |
| Emoji | Emoji | none: the emoji is plain text | not a kind: write the emoji in TEXT |

- The character is `$`, as in the desktop app. The web app uses `@` for mentions.
- Inside a line of text, `@[label](target)` writes a mention with the character `@`, as the web
  app's `@` menu does, and `$formula$` an inline formula (see COMMANDS.md). `--reminder` on `date`
  adds `reminder_id` (a new UUID) and `reminder_option`, as the web app's reminders do.
- **Date.** The desktop app stores the local time without a zone (`2026-01-02T15:30:00.000`); the
  web app stores a fixed moment: its date picker UTC with a `Z`, its `@` menu the local offset
  (`2026-01-02T15:30:00-05:00`). `appf` stores a fixed moment too: `YYYY-MM-DD` gives midnight
  without a zone and `include_time: false`; `YYYY-MM-DDTHH:MM` gives `include_time: true` and the
  offset of this computer's time zone on that day (`2026-01-02T15:30:00.000-05:00`); a final `Z` or
  an offset such as `-05:00` is kept. With no `--date`, it is today's local date.
- **Reminder.** `--reminder` adds `reminder_id` (a new UUID) and `reminder_option` to the date
  mention, and nothing else: the web app's date picker writes only these two keys into the
  document and sends no other request (AppFlowy-Web 0.22.6, `MentionDate.tsx` and
  `reminder-options.ts`); the server reads the reminder from the document. The reminders
  `atTimeOfEvent` to `twoHoursBefore` need a time in `--date`, as the web app offers them only for
  a date with a time; the same holds for `?reminder=` inside a line.

## Databases

| Desktop item | Web item | `ty` | `data` written by `appf` | `doc add` kind |
|---|---|---|---|---|
| Grid | Grid | `grid` | `{"parent_id": "<document>", "view_id": "<view>", "view_ids": ["<view>"], "database_id": "<database>"}` | `grid` |
| Kanban | Kanban | `board` | the same keys | `board` |
| Calendar | Calendar | `calendar` | the same keys | `calendar` |
| Linked Grid | Linked Grid | `grid` | the same keys, `view_id` is a new view of an existing database | `linked-grid --db` |
| Linked Kanban | Linked Kanban | `board` | the same | `linked-board --db` |
| Linked Calendar | Linked Calendar | `calendar` | the same | `linked-calendar --db` |
| not checked | Timeline | `timeline` | the same keys as a new grid | `timeline` |
| not checked | Dashboard | `dashboard` | the same keys, `view_id` is the dashboard | `dashboard` |
| not checked | List | `list` | the same keys | `list` |
| not checked | Gallery | `gallery` | the same keys | `gallery-database` (`gallery` is the photo gallery) |
| not checked | Feed | `feed` | the same keys | `feed` |
| not checked | Chart | `chart` | the same keys | `chart` |
| not checked | Linked Timeline, Linked Dashboard, Linked List, Linked Gallery, Linked Feed, Linked Chart | the same as the new one | the same, `view_id` is a new view of an existing database | `linked-timeline`, `linked-dashboard`, `linked-list`, `linked-gallery`, `linked-feed`, `linked-chart`, each with `--db` |

- The desktop app writes `{"parent_id", "view_id"}`. The web app adds `view_ids` and `database_id`.
  `appf` writes all four (and leaves `database_id` out only when the server did not give it).
- **New grid, board or calendar.** `appf` creates a page of the wanted layout under the document. Server 0.22.6
  answers with a container page (it carries the name) and one view inside it ("Grid", "Board" or
  "Calendar"); the block points at that view. With no name, the server names the page
  "New database".
- **New timeline, list, gallery, feed or chart.** `appf` sends the request of the web app,
  `v2/page-view/database/default`, with ids that it makes itself. The server chooses the fields. The
  database starts with three empty rows, a timeline with none. With no name, the page is called
  "New Database". The date field of a timeline gets the time zone saved in the user's profile, or UTC;
  the web app takes the one of the browser.
- **New dashboard.** The server makes no database as a dashboard. As the web app does, `appf` makes a
  grid, adds a view named "Dashboard" next to it, and writes the empty settings of a dashboard
  (`layout_settings["9"]`: `rows` and `global_filters`). The block shows the dashboard; `--name` names
  the page of the grid.
- **Linked grid, board or calendar.** `appf` does as the web app does: it asks the server for a new view of the
  database under the document (`embedded: true`), named "View of NAME" unless `--name` is given.
  NAME is the name of the database's page, as in the web app's list of databases, whether `--db`
  gives that page, one of its views, or the database id. The desktop app creates the linked view
  under the source database and sets `parent_id` to the source view. `--db` takes the path or view id
  of a database page or view, or a database id.
- **Linked timeline, list, gallery, feed or chart.** The request is `v2/page-view/database-view/default`.
  The new view starts with the settings of the view that `--db` names, or of the first view of the
  database that is not a dashboard. For a timeline, the server adds a date field to a database that has
  none.
- **Linked dashboard.** The request is the older `page-view/{DOC}/database-view` with layout 11, as in
  the web app. When `--db` gives the database (its page, a table view, or its id), the dashboard
  starts empty: `appf` writes `layout_settings["9"]` with empty `rows` and `global_filters`. When
  `--db` names one of its dashboards (as the web app's list offers them under the database), the new
  dashboard starts as a copy, as the web app's `duplicateLinkedDatabaseDashboardView` does:
  - It copies the whole `layout_settings["9"]` of that dashboard.
  - Each widget view that the dashboard owns (`extra.dashboard_owner` in the folder, or
    `dashboard_owner` on the view in the database) gets a copy: a new view of the same layout and
    name, asked for beside the original (`page-view/{VIEW}/database-view`, under the same parent),
    with the original's `field_orders`, `field_settings`, `form_field_settings`, `filters`, `groups`,
    `layout_settings`, `sorts`, `calculations`, `open_pages_in` and visible `row_orders`. The copy
    is owned by the new dashboard, in the database and in the folder `extra`, and the new
    dashboard's widgets point at the copies. Other widgets keep showing the same views.
  - A failure after the first view is made names every page to remove.
- **Repeats.** When the server answers the `v2` requests with "retry later" (code -5), `appf` sends the
  same request again, at most 16 times in 30 seconds, as the web app does. After any other failure it
  does not repeat: the database could be there already.

## Not supported

| Item | App | Why |
|---|---|---|
| Continue writing, AI writer, Ask AI anything | both | AI items: not wanted in the command line. |
| Emoji | both | Not a block: write the emoji in TEXT. |
| AI meeting notes (`ai_meeting`) | web | AI item. |
| Google Drive (`google_drive`) | web | Web-only block; it needs a Google account linked in the web app. |
| Outline `depth`, image height | both | Settings changed after the block exists, not by the menu item. `doc align`, `doc table`, `doc columns`, `doc toggle` and the colour commands change the others. |
