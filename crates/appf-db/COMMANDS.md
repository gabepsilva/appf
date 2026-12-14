# appf db

`<DB>` is a database id, or the PATH or view id of a grid, board, calendar or other database view
(for example `QA/Bugs` or a view id). The id that `appf ls` shows for a database works too.
Add `--json` for raw JSON.

## appf db list
Lists the databases of the workspace with the names of their views.

    appf db list

## appf db fields
Shows the id, name and type of each field. The primary field is marked.

    appf db fields QA/Bugs

## appf db rows
Lists rows as a table, one column per field. Long values are cut at 40 characters.
A checklist shows as `[x] done task, [ ] open task`.
`--limit N` shows the first N rows. `--updated-after` keeps rows changed after an ISO time.

    appf db rows QA/Bugs --limit 20 --updated-after 2026-12-01T00:00:00Z

## appf db row get
Shows one row with all cells and its document text.

    appf db row get QA/Bugs a0000007-0000-4000-8000-000000000007

## appf db row add
Creates a row. Give cells as `--cell 'Field name=value'` (a field id works too).
Values: multi select `a,b`; checkbox `true` or `false`; date `2026-12-24` or
`2026-12-24T10:00:00Z`; checklist `a,b`, or a JSON list to tick tasks:
`Tasks=["a", {"name": "b", "done": true}]`. `--doc TEXT` or `--doc-file F` sets the row's document (Markdown).
A number is digits such as `42`, `-3.5` or `1.5e3`, at most 28 digits long. Text, a currency sign, a percent sign
or a thousands separator is refused and nothing is written. appf stores the number as plain digits (`1.5e3` as `1500`).
An empty value (`Count=`, `Due=`) means no number or no date.
A date with a time shows the time, a date alone hides it. A time without a zone is UTC. A date alone is
stored as noon UTC, so it is the same day from UTC-12 to UTC+11 and the next day further east.
Every value is checked before the row is made. What `db row set` refuses is refused here too.
appf makes the row first and then writes its checklist and date cells through the collab, as `db row set` does.
When that second step fails, the row exists: the error gives its id, the cells that are not set and the
`appf db row set` command that sets them. Run that command, not `db row add`, which would make a second row.
A select value must be an option the field has. If not, nothing is written; add it with `db field option add`.

    appf db row add QA/Bugs --cell 'Title=Crash on start' --cell 'Done=false' --doc-file notes.md

## appf db row upsert
Creates or updates a row by its key. The same key twice gives one row, updated.
The row is in every view, like a row made by `db row add`.
The server makes the row id from the key. The web app shows a row only when its id has the
form of a random id. So appf adds a hidden ending to the key when the plain key gives another form.
Another program that upserts with the plain key then reaches a different row.
The ending starts with the character U+001F, so a key must not hold that character.
`--json` shows the key that was sent as `pre_hash`.
`--raw-key` sends the key as it is. Use it for a row another program made with the plain key.
When the web app may not show that row, appf adds a note. Without `--raw-key` appf picks a key form
that shows, which addresses a different row.
A key must not be empty.
Cells take the values of `db row add`. An empty date (`Due=`) clears the date of the row.
On a row that exists, a checklist also takes the changes of `db row set`, such as `Tasks={"check":["a"]}`.
When the checklist or date cells cannot be written after the row, the error gives the row id, the cells that
are not set and the `appf db row set` command. Running the same upsert again also works.
Notes go to standard error, or into the `notes` list with `--json`.
When an older row exists under the plain key, appf says so and names the command that deletes it.
When the row was deleted before, the upsert shows it again in every view.

    appf db row upsert QA/Bugs --key bug-1 --cell 'Title=Crash on start'

## appf db row set
Changes cells of an existing row. Written through the collab, like the web app does.
Nothing is written when one value is wrong. Select cells need an existing option name.
The values are those of `db row add`. An empty value clears the cell, a date too (`Due=`).
A checklist list replaces the whole checklist: a task not marked as done is unticked. To change single
tasks, give an object with one or more of `add`, `remove`, `check` and `uncheck`:
`Tasks={"check":["a"],"add":["c"]}`.
A date replaces the start, the end and the shown time of the cell; a reminder stays.

    appf db row set QA/Bugs a0000007-0000-4000-8000-000000000007 --cell 'Done=true'

## appf db row rm
Deletes rows the way the web app does: hidden in every view.
Needs `--yes`. Without it, appf lists the rows it would delete and ends with an error. The list shows
the id, the primary cell and up to three other filled cells of each row. An unticked checkbox and an
empty checklist do not count as filled.

    appf db row rm QA/Bugs a0000007-0000-4000-8000-000000000007 --yes

## appf db field add
Adds a field. Types: text, number, date, select, multiselect, checkbox, url, checklist (or 0 to 7).

    appf db field add QA/Bugs Count --type number

## appf db field rename
Usage: `appf db field rename <DB> <FIELD> <NEW_NAME>`.
Gives a field a new name. `<FIELD>` is the field name (case does not matter) or the field id.
A name that another field has is refused, and appf names that field. Give another name, or rename that field first.

    appf db field rename QA/Bugs Count Amount

## appf db field rm
Usage: `appf db field rm <DB> <FIELD> --yes`.
Deletes a field for good, with its place, its settings, its filters and its sorts in every view.
`<FIELD>` is the field name (case does not matter) or the field id.
Needs `--yes`. Without it, appf says what it would delete and ends with an error.
The cells of the field stay in the stored rows, but no longer show.
The primary field cannot be deleted. A board grouped by the field keeps its grouping, as in the web app;
choose another "Group by" field for that board in the app. appf says so in a note on standard error,
or in the `notes` list with `--json`.

    appf db field rm QA/Bugs Amount --yes

## appf db field option add
Usage: `appf db field option add <DB> <FIELD> <NAME>...`.
Adds options to a select or multi select field. An option the field has already is left as it is.
A board grouped by the field gets a column for each new option.

    appf db field option add QA/Bugs Status Blocked 'Needs review'
