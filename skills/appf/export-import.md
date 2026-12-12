# Export and import Markdown

## Export

```bash
appf export "General/Notes/Meeting" -o meeting.md      # a page without children: one file
appf export "General" -o ./general-2026-12-24          # a space, or a page with children: a folder
```

- **Export to a new folder every time**, for example with the date in its name. `appf` also accepts
  the folder of an earlier export, but then it can leave out pages whose text changed, count them as
  `unchanged` and exit with code 0. It also keeps the files of renamed pages and adds copies of pages
  that share a name.
- A single file is never overwritten: the new one gets ` (2)` in its name. The output says which
  path was written.
- Grids, boards, calendars and chats are skipped. Read a database with `appf --json db rows`.
- **Exit code 0 does not mean that every page came out.** Read the counts in the summary, or
  `failed`, `failures` and `skipped_views` with `--json`.

Export is a copy to read or to back up the text. Some blocks have no Markdown form, so an export
that is imported again is not the same page.

## Import

```bash
appf import "General" ./notes                          # a folder: a page, with a page for each file
appf import "General" report.md --title "Report"       # one file
```

- A folder becomes a page, and its `README.md` or `index.md` becomes the text of that page.
- Local images inside the folder are uploaded. An image outside it is a warning and is not uploaded.
- **Import always makes new pages.** Running it again makes a second set. To change a page that
  exists, see [write.md](write.md).
- Exit code 0 can come with errors. Read the last line, or `error_count`, `errors` and `warnings`
  with `--json`.

`created_pages` in `--json` lists each new page with its `view_id`.
