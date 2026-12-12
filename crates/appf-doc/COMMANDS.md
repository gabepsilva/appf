# Document commands

PATH is `Space/Page/Sub` (names match without case) or an id. A bare id is
used as the document id with no folder lookup, so a database row's document
works too. Add `--json` before the command name for JSON output.

## doc get

Print a document. Markdown by default; `--format json` prints the server's
JSON form of the document (blocks, children map, text map).

    appf doc get <PATH> [--format markdown|json]

    appf doc get "General/Notes/Meeting"

## doc blocks

List the top-level blocks in order: index, block id, type, and a short text
preview. Use it to find a block id or a place for `--index`. It warns when a
child list names a block that does not exist.

    appf doc blocks <PATH>

    appf doc blocks "General/Notes/Meeting"

## doc append

Add Markdown at the end of a document. The text comes from `--file`,
`--content`, or standard input.

    appf doc append <PATH> [--file F | --content TEXT]

    echo "- one more point" | appf doc append "General/Notes/Meeting"

## save

Make a new page under PARENT_PATH with Markdown as its content, and print the
new page's view id.

    appf save <PARENT_PATH> <TITLE> [--file F | --content TEXT]

    appf save "General/Notes" "Summary" --file summary.md

## doc video

Put a video block into a document. `--url` links a video on the web.
`--file` uploads a local file into the document's file storage first.
`--index` sets the top-level position (0 is the top); the default is the end.

    appf doc video <PATH> (--url URL | --file LOCAL) [--name NAME] [--index N]

    appf doc video "General/Notes/Meeting" --file demo.mp4 --name "Demo"

## doc image

Put an image block into a document, from a link or an uploaded file.

    appf doc image <PATH> (--url URL | --file LOCAL) [--index N]

    appf doc image "General/Notes/Meeting" --url https://example.com/chart.png --index 0

## doc rm-block

Remove blocks by id. Each block leaves its parent's child list, and the block,
everything inside it, and their texts are deleted. If one id is unknown,
nothing is changed.

    appf doc rm-block <PATH> <BLOCK_ID>...

    appf doc rm-block "General/Notes/Meeting" 7eecf53097 MjMt60s-4r

## Rows: `row:<ROW_ID>`

Every `doc` command takes `row:<ROW_ID>` in place of PATH. It names the body of a database row: the
page you see when you open the row. `appf db rows <DATABASE>` lists the row ids.

- A command that writes makes the body first when the row has none, and marks the row as having
  content.
- `doc add` refuses `sub-page` and the database kinds on a row.

```bash
appf doc video row:a0000008-0000-4000-8000-000000000008 --file run.mp4 --name "Run on Ubuntu"
appf doc blocks row:a0000008-0000-4000-8000-000000000008
```

## doc add

Add one block of the kind that a "/" menu item of the AppFlowy apps makes, and print the new block
id. TEXT is the text of the block; Markdown marks such as `**bold**` and `[a link](https://...)`
work. `--index` sets the top-level position (0 is the top); the default is the end.
[SLASH.md](SLASH.md) lists every "/" item, the block it makes, and the items that are not here.

    appf doc add <PATH> <KIND> [TEXT] [--index N] [options of the kind]

| KIND | Options | What it adds |
|---|---|---|
| `text`, `heading1`..`heading3`, `bulleted-list`, `numbered-list`, `quote` | TEXT | A block with that text. |
| `todo` | TEXT, `--checked` | A to-do item, ticked with `--checked`. |
| `toggle-list`, `toggle-heading1`..`toggle-heading3` | TEXT | A line that folds what is under it. |
| `callout` | TEXT, `--icon EMOJI` | A callout. |
| `code` | TEXT, `--file F` or `-` for standard input; `--language LANG` | A code block. The text is kept as it is. |
| `mermaid` | TEXT or `--file F` | A code block with the language `mermaid` (web app). |
| `divider`, `outline` | none | A divider line; the table of contents of the page. |
| `math` | `--formula F` or TEXT | A math equation block. |
| `image`, `video` | `--url URL` or `--file LOCAL`; `--name` for a video | The same blocks as `doc image` and `doc video`. |
| `file` | `--url URL` or `--file LOCAL`, `--name NAME` | A file attachment. `--file` uploads into the document's storage. |
| `bookmark`, `embed` | `--url URL` | A link preview card; an embedded link. |
| `gallery` | `--url URL` and `--file LOCAL`, each any number of times | A photo gallery. |
| `columns` | `--cols 2..4` | Columns side by side, each with one empty paragraph. |
| `table` | `--rows R`, `--cols C` (default 2 by 2) | A table of empty cells. |
| `sub-page` | TEXT or `--name NAME` | A new page under this one, and the block that shows it. |
| `page-link` | `--page PATH`, TEXT before it | A paragraph with a link to a page. |
| `date` | `--date YYYY-MM-DD[THH:MM]` (default today), TEXT before it | A paragraph with a date. |
| `inline-math` | `--formula F`, TEXT before it | A paragraph with an inline formula. |
| `grid`, `board`, `calendar` | TEXT or `--name NAME` | A new database inside the page. |
| `linked-grid`, `linked-board`, `linked-calendar` | `--db PATH`, `--name NAME` | A new view of an existing database, shown inside the page. |

An option that does not go with the kind is refused before anything is sent. `--db` takes the path
or view id of a database, or a database id (`appf db list`). `sub-page` and the database kinds
create a page first; they do not work on a row body (`row:<ROW_ID>`).

    appf doc add "General/Notes/Meeting" heading2 "Decisions"
    appf doc add "General/Notes/Meeting" todo "Send the **minutes**" --index 0
    appf doc add "General/Notes/Meeting" code --language rust --file src/main.rs
    cargo --version | appf doc add "General/Notes/Meeting" code -
    appf doc add "General/Notes/Meeting" file --file report.pdf --name "Report"
    appf doc add "General/Notes/Meeting" table --rows 3 --cols 4
    appf doc add "General/Notes/Meeting" page-link "See " --page "General/Notes/Plan"
    appf doc add "General/Notes/Meeting" linked-grid --db "QA/Bugs"
    appf --json doc add "General/Notes/Meeting" sub-page "Action items"
