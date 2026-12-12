# appf db

`<DB>` is a database id, or the PATH or view id of a grid, board or calendar view
(for example `QA/Bugs` or a view id). Add `--json` for raw JSON.

## appf db list
Lists the databases of the workspace with the names of their views.

    appf db list

## appf db fields
Shows the id, name and type of each field. The primary field is marked.

    appf db fields QA/Bugs

## appf db rows
Lists rows as a table, one column per field. Long values are cut at 40 characters.
`--limit N` shows the first N rows. `--updated-after` keeps rows changed after an ISO time.

    appf db rows QA/Bugs --limit 20 --updated-after 2026-12-01T00:00:00Z

## appf db row get
Shows one row with all cells and its document text.

    appf db row get QA/Bugs a0000007-0000-4000-8000-000000000007

## appf db row add
Creates a row. Give cells as `--cell 'Field name=value'` (a field id works too).
Values: multi select `a,b`; checkbox `true` or `false`; date `2026-12-24` or
`2026-12-24T10:00:00Z`; checklist `a,b`. `--doc TEXT` or `--doc-file F` sets the row's document (Markdown).

    appf db row add QA/Bugs --cell 'Title=Crash on start' --cell 'Done=false' --doc-file notes.md

## appf db row upsert
Creates or updates a row by its key. The server derives the row id from the key.
Such a row is listed by `db rows`, but the server does not add it to the views of the web app.

    appf db row upsert QA/Bugs --key bug-1 --cell 'Title=Crash on start'

## appf db row set
Changes cells of an existing row. Written through the collab, like the web app does.
Nothing is written when one value is wrong. Select cells need an existing option name.

    appf db row set QA/Bugs a0000007-0000-4000-8000-000000000007 --cell 'Done=true'

## appf db row rm
Deletes rows the way the web app does: hidden in every view.

    appf db row rm QA/Bugs a0000007-0000-4000-8000-000000000007

## appf db field add
Adds a field. Types: text, number, date, select, multiselect, checkbox, url, checklist (or 0 to 7).

    appf db field add QA/Bugs Count --type number
