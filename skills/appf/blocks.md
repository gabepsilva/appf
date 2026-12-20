# Add a block

`appf doc add <PATH> <KIND> [TEXT]` adds one block and prints its id. `appf doc add --help` lists
every kind with its options. For plain Markdown text at the end of a page, `doc append` is shorter.

```bash
appf doc add "General/Notes" heading2 "Decisions"
appf doc add "General/Notes" todo "Send the **minutes**" --index 0
appf doc add "General/Notes" callout "Read this first" --icon "⚠️"
appf doc add "General/Notes" callout "The steps" --icon interface_essential/text-flow-rows --color blue
appf doc add "General/Notes" code --language rust --file src/main.rs
appf doc add "General/Notes" date "Due " --date 2026-12-24
appf doc add "General/Notes" page-link "See " --page "General/Plan"
```

TEXT is one paragraph and takes Markdown marks: `**bold**`, `*italic*`, `<u>underline</u>`,
`~~strikethrough~~`, `` `code` ``, `[a link](https://example.com)`, and
mentions and formulas anywhere in the line, such as `@[Plan](General/Plan)` and `$a^2$` (see
[write.md](write.md)). `code` keeps its text as it is. `date` takes `--reminder oneHourBefore` and the
other reminders of the web app. `doc callout-icon` changes the icon of a callout that is on the page.

## Table

```bash
printf '%s\n' '| Item | Price |' '| --- | --- |' '| **Tea** | 2 |' |
  appf doc add "General/Notes" table -
```

The first row is the header. The input holds one table and nothing else. The limit is 100 rows and
50 columns. Use a database for data that people sort, filter or update.

```bash
appf doc table "General/Notes" <TABLE_ID> --header-row off --header-column on \
  --row-color 1=lemon --column-color 0=azure --column-width 0=143
```

`doc table` changes a table that exists. Rows and columns are counted from 0, row 0 is the first one.
Widths are 120 pixels or more; `default` takes a colour or a width away.

## Toggles

```bash
appf doc add "General/Notes" toggle-heading2 "Details" --collapsed   # starts folded
appf doc toggle "General/Notes" <BLOCK_ID> --unfold                  # or --fold
```

## Columns

```bash
appf doc add "General/Notes" columns --text='### Left' --text='- a list item'
```

2 to 10 columns, one `--text` for each, from left to right. Each `--text` can hold several Markdown
blocks. To change a columns block that exists:

```bash
appf doc columns "General/Notes" <COLUMNS_ID> --add '### Friday'       # at the right; --at 0 is the left
appf doc columns "General/Notes" <COLUMNS_ID> --ratios 0.5,0.25,0.25   # the share of every column
```

## Databases and pages inside a page

| Kind | What it makes |
|---|---|
| `grid`, `board`, `calendar`, `timeline`, `dashboard`, `list`, `gallery-database`, `feed`, `chart` | A new database. `gallery` without `-database` is a photo gallery. |
| `linked-grid`, `linked-board`, `linked-calendar`, `linked-timeline`, `linked-dashboard`, `linked-list`, `linked-gallery`, `linked-feed`, `linked-chart` with `--db` | A view of a database that exists. Edits there change the same rows. |
| `sub-page` | A new page under this one. |
| `page-link` with `--page` | A link to a page that exists. |

Name a new database or view with TEXT or with `--name "Bugs"`, not both.

`--json` gives the new page as `created_view_id` and the database as `database_id`. For a new
database, `created_view_id` is the view inside it, always called after its kind, such as `Grid` or
`Timeline`. To rename or trash the database, take the id of the page with your name from
`appf ls <PATH>`. The `db` commands take both. A new dashboard is a page of its own, next to the page
with your name: to trash it, trash both.

`linked-dashboard --db` with a dashboard (its view id or path) starts as a copy of that dashboard, with
its own copies of the tables and charts made on it; with the database it starts empty.

The first three rows of the table do not work on a row body (`row:<ROW_ID>`).

When the error says that a page was created but its block was not added, trash that page as the
message says, then run the command again. When it says that a database may have been created, look
with `appf ls <PATH>` first.

## Place

Without `--index` the block goes last. `--index` counts top-level blocks only. To put a block inside
another one, see "Write in the middle of a page" in [write.md](write.md).

Images, videos, files and galleries: [files.md](files.md).
