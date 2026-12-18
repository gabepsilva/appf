# Export and import Markdown

## Export

```bash
appf export "General/Notes/Meeting" -o meeting.md      # a page without children: one file
appf export "General/Notes/Meeting" -o notes/          # ... into the folder notes, made if missing
appf export "General" -o ./general-2026-12-24          # a space, or a page with children: a folder
```

- **A new folder gives a clean copy.** An export into the folder of an earlier export brings the
  changed pages up to date there. The files of renamed and deleted pages stay. A file that was edited
  by hand is kept as `Page.md.local-copy` when its page changed too, and a warning names it.
- A single file is never overwritten: the new one gets ` (2)` in its name. The output says which
  path was written.
- Databases of every kind and chats are skipped. Read a database with `appf --json db rows`.
- Exit code 1 can come with a part of the pages written. Read `failed`, `failures` and
  `skipped_views` with `--json`.

Markdown cannot hold everything, such as colours, callouts and mentions. The `note:` line, or `losses`
with `--json`, says what this export lost. Tell the user when the export is meant as a backup, or
when pages would be deleted because of it.

## Import

```bash
appf import "General" ./notes                          # a folder: a page, with a page for each file
appf import "General" report.md --title "Report"       # one file; only here --title works
appf import "General" plan.docx                        # an HTML, Word or PDF file: one page
appf import "General" export.zip --from notion         # a Notion or Confluence export: its pages
```

- A folder becomes a page, and its `README.md` or `index.md` becomes the text of that page.
- Local images inside the folder are uploaded. An image outside it is a warning and is not uploaded.
- **Import always makes new pages.** Running it again makes a second set. To change a page that
  exists, see [write.md](write.md).
- A CSV, Notion or Confluence import that the server gives up because the workspace changed while
  it worked is tried again by `appf` (at most 3 tries; a note on stderr says so). If the error says
  pages appeared under PATH, look at them before you run the command it gives.
- Exit code 0 can come with errors. Read the last line, or `error_count`, `errors` and `warnings`
  with `--json`.

`created_pages` in `--json` lists each new page with its `view_id`.
