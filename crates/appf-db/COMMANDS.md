# appf db

`<DB>` is a database id, or the PATH or view id of a grid, board, calendar or other database view
(for example `QA/Bugs` or a view id). The id that `appf ls` and `appf page create` show for a database
works too: the page of a database with several tabs stands for its first tab, the one the web app opens. `db view rm` and `db view rename` need the tab itself: given such a page they refuse and list the tabs.
Add `--json` for raw JSON.

## appf db list
Lists the databases of the workspace with the names of their views.

    appf db list

## appf db fields
Shows the id, name, type and settings of each field. The primary field is marked.
The fields come in the order of a view, as its columns show them: the view that `<DB>` names (for the page of a
database with several tabs, its first tab, as for every `db` command), or else the database's first view
(the one it was made with). So `db fields` and `db view fields` give the same order. The primary field comes first when that view does not
place it; a field the view does not list comes last. `--json` gives the same list in the same order.
The settings are the expression of a formula, the options of a select field, the database a relation links
to, what a rollup works out, and the formats. With `--json` the expression is also in `formula`, with field names.
A date, created-time or edited-time field shows the date and time format it stores, such as `friendly, 24-hour`,
and nothing when it stores none. A rollup with `count-value` or `percent-value` names the options it counts:
`count-value of Status (Done, Blocked) through Tasks`. A media field shows `file names shown` or
`file names hidden`.

    appf db fields QA/Bugs

## appf db rows
Lists rows as a table, one column per field, in the order of the view's columns (the same view and order as
`db fields`); hidden fields are shown too, without `--as-view`. Long values are cut at 40 characters.
A checklist shows as `[x] done task, [ ] open task`.
A date, created-time or edited-time cell shows as the web app shows it: in the time zone of this computer, in
the date and time format of its field, or else of your account (`appf account`), or else `MM/DD/YYYY` and a
12-hour clock. A date shows its time when the cell includes one and a range as `start → end`; a created or
edited time shows its time when its field includes the time. A formula that gives a date uses the format of
your account. `--json` keeps the stored value of a date cell (`start`, `end`, `pretty_start_datetime`, ... as
the server gives them).
Formula and rollup fields show their value, worked out by `appf` as the web app does, with the clock and the
time zone of this computer. A number field with a currency or percent format shows as the web app writes it,
with at most two decimals and no trailing zeros (`$10,000`, `$1,234.5`); a plain number keeps its digits. A count
rollup of a row with no linked rows is `0`; a percent, sum or date rollup of it stays empty. An earliest, latest or date-range rollup shows its dates in the format of the field it rolls up, or else as `MM/DD/YYYY` with a 12-hour clock, as the web app does (not in the account's style). A relation shows the
titles of its rows and a person field shows names. A linked row that was deleted from its database is left
out of the relation cell and of a formula over it, as in the web app; a rollup still counts it, as the web app does,
and so does a filter on the relation: `is empty`, `is not empty`, `contains` and `does not contain` judge the rows
the cell stores, so a cell whose linked rows were all deleted shows empty and is still `not empty`, as in the web
app. `--json` keeps the stored ids. A formula that
does not work shows as `error: ...`; with `--json` the reason is in `cell_errors` of the row.
`--limit N` shows the first N rows. `--updated-after` keeps rows changed after an ISO time.

    appf db rows QA/Bugs --limit 20 --updated-after 2026-12-01T00:00:00Z

`--filter 'FIELD CONDITION VALUE'` keeps the rows that fit. Repeat it for more filters: a row must fit all of
them, or one of them with `--any`. `--sort FIELD` or `--sort 'FIELD desc'` sorts; repeat it for more fields.
`--search TEXT` keeps the rows that hold the text in a cell. `--limit` counts after the filters and the sorts.
`--as-view` shows the rows as the view in `<DB>` shows them: its filters, its sorts and its fields in its order.

    appf db rows QA/Bugs --filter 'Status is Open' --filter 'Found before 2026-12-01' --sort 'Found desc'
    appf db rows QA/Bugs --filter 'Severity is Major' --filter 'Owner is empty' --any

| Field | Conditions |
|---|---|
| text, url, select, formula with text | `is`, `is not`, `contains`, `does not contain`, `is empty`, `is not empty` |
| text, url, formula with text | `starts with`, `ends with` too |
| number, time, formula with a number | `=`, `!=`, `>`, `>=`, `<`, `<=`, `is empty`, `is not empty` |
| checkbox | `is checked`, `is unchecked` |
| checklist | `is complete`, `is incomplete` |
| date, created-time, edited-time | `on`, `before`, `after`, `on or before`, `on or after` with a date or `today`, `yesterday`, `tomorrow`; `between A and B`; `is this week`, `is last week`, `is next week`; `is in the past 7 days`, `is in the next 2 weeks`; `is empty`, `is not empty` |
| person, created-by, edited-by, relation | `contains`, `does not contain`, `is empty`, `is not empty` |

For a select or multi select field, `is` and `is not` take a list of options: `Status is New, Confirmed` keeps the
rows with any of these options and no other. For a select field `is any of` and `is not any of` mean the same. For a
multi select field they mean `contains` and `does not contain`, the conditions of the web app's menu: a row with one
of the options counts, also when it has other options too.

    appf db rows QA/Bugs --filter 'Status is New, Confirmed'

Write `end` before the condition of a date to look at the end of a range: `Due end before 2026-12-24`.
A date in a filter asks about a day, as this computer counts it. A time zone in any form (`Z`, `UTC`,
`+08:00`, `-0330`) is refused, and so is a day that does not exist, such as `2025-02-30`.
Put a value in quotes when it looks like a condition: `Title is "empty"`.
When a field name is not known, the error lists the fields in the order of the view's columns.
Field names and select options do not need the same upper and lower case. A field name can have spaces.

## appf db row get
Shows one row with all cells and its body. The fields come in the order of the view's columns, as in
`db fields` and `db rows`. Formulas, rollups, names and dates show as in `db rows`.
The body shows as `appf doc get row:<ROW_ID>` prints it, as Markdown, one block after the other; `--json` has
the same text in `doc`. When the body cannot be read, the cells still show, with the body as the plain text the
server sends and a note on stderr.
The row is given by its id; `appf db rows <DB>` lists the ids. A title is refused: `db row get`, `set`, `rm`,
`duplicate` and `add --before/--after` say that it is not a row id, and ask nothing of the server.
It also shows the row's icon and cover; `--json` has them as `icon` and `cover`.
A date cell with a reminder shows it after the date: `(reminder oneDayBefore, at 2026-12-23T09:00:00+01:00)`,
in the time zone of this computer. With `--json` the cell has `reminder_id` and a `reminder` object with
`id`, `option`, `scheduled_at` and `in_your_reminders`. A reminder is private to the member who set it:
when the cell links a reminder that is not in your reminders, `option` and `scheduled_at` are `null` and the
text says `reminder, not in your reminders`. `option` is `custom` for a time that matches no option.
When appf cannot read your reminders, it says so on standard error, `in_your_reminders` is `null` and
the text says `reminder, unknown: your reminders could not be read`.

    appf db row get QA/Bugs a0000007-0000-4000-8000-000000000007

When two or more fields have the same name, `db row get` and `db rows` show the primary field (or
the first one) under its name and each other one as `NAME-FIELD_ID`, the same in every row.

## appf db row add
Creates a row. Give cells as `--cell 'Field name=value'` (a field id works too).
A field id always names that field. When two fields have the same name, give the field id: a name
names the first field that has it in the order of the view's columns (the order of `db fields`), the same in
every run, as in `db row set`. The same holds for `db row upsert` and `--template`.
When a field name is not known, the error lists the fields in that order; so do `db row set`, `db row upsert`
and `db field option add`.
When the view cannot be read, the row commands still work and that list comes as the server sends it; but when
two fields have the same name they stop before any write, because a name could mean either field.
Values: multi select `a,b`; checkbox `true` or `false`; date `2026-12-24` or
`2026-12-24T10:00:00Z`; checklist `a,b`, or a JSON list to tick tasks:
`Tasks=["a", {"name": "b", "done": true}]`. `--doc TEXT` or `--doc-file F` sets the row's body (Markdown).
A date without a time shows no time in the web app and is stored at noon UTC. To choose the moment, write the time zone
after the day: `2026-12-24+08:00` is the midnight that starts the day there, as the web app stores a day picked in
that zone, and `2026-12-24Z` is midnight UTC. `{"start":"2026-12-24+08:00","end":"2026-12-26+08:00"}` is a range. For
any other moment write `{"start":"2026-12-24T09:30:00Z","include_time":false}`.
A number is digits such as `42`, `-3.5` or `1.5e3`, at most 28 digits long. Text, a currency sign, a percent sign
or a thousands separator is refused and nothing is written. appf stores the number as plain digits (`1.5e3` as `1500`).
An empty value (`Count=`, `Due=`) means no number or no date.
A day that does not exist, such as `2025-02-30`, or a time after `23:59` is refused and nothing is written.
A date with a time shows the time, a date alone hides it. A time without a zone is UTC. A date alone is
stored as noon UTC, so it is the same day from UTC-12 to UTC+11 and the next day further east.
Every value is checked before the row is made. What `db row set` refuses is refused here too.
appf makes the row first and then writes its checklist and date cells through the collab, as `db row set` does.
When that second step fails, the row exists: the error gives its id, the cells that are not set and the
`appf db row set` command that sets them. Run that command, not `db row add`, which would make a second row.
A relation takes titles or ids of rows of the related database, `Apple,Pear`. A person field takes the names,
emails or ids of members. Write a name that holds a comma in a JSON list: `["Salt, fine"]`.
A media field takes local files and web addresses, `Photos=./shot.png,https://example.com/plan.pdf`. appf uploads
a local file and stores it with its name and its kind (image, video, document and so on), as the web app does,
so an image can be the cover of the row (`db row cover --media`). appf checks every cell of the command before
it uploads a file: a file that is not there, a person or a row nobody knows, or a value its field refuses uploads
nothing. The files are uploaded before the row is written: when a later upload or the write of the row fails,
the files uploaded so far stay in storage. An uploaded file belongs to the view the command names, so
`appf file ls` of that grid lists it. For an address the name is its last
part and the kind follows the ending of that name; for an address of a file stored on this server without an
ending, as `appf file upload` prints it, the kind is the type the server holds for the file. Write a path that
holds a comma in a JSON list: `["a,b.png"]`.
A time field takes a length of time: `1h30m`, `45m` or `08:30`.
Formula, rollup, created and edited fields have no value to set.
When a relation is two-way, appf changes the rows on the other side too.
A relation field with `--limit one` takes one row; a list of two or more is refused and nothing is written. When the
field on the other side has that limit, the row linked there now takes the place of the one it held, and that one
loses its link, as in the web app.
A select value must be an option the field has. If not, nothing is written; add it with `db field option add`.

The body is read with the Markdown reader of `appf doc append`, so it reads as it would on a page:
`<WORD>` stays text, mentions and checklists work. appf reads it and looks up its mentions before it
makes the row, so a mention of a member or a page that is not there is refused and no row is made.
A body that holds only spaces, tabs and line breaks is no body. The body is written after the row is
made. When none of it could be written, the row exists: the error gives its id and the
`appf doc append row:<ROW_ID> --file <FILE>` command that writes it. Run that, not `db row add` again.
When only part of it, or all of it, was written, the error says so and does not give that command:
look at the body with `appf doc get row:<ROW_ID>` first.

`--before ROW` or `--after ROW` (a row id) puts the new row just above or below that row, as the row menu's
"Insert record above" and "Insert record below" do. It goes there in every view that has that row; a view
without it gets the new row at the end. appf makes the row at the end and then moves it.

    appf db row add QA/Bugs --cell 'Title=Crash on start' --cell 'Done=false' --doc-file notes.md
    appf db row add QA/Bugs --cell 'Title=Second crash' --after a0000007-0000-4000-8000-000000000007

`--template NAME` starts the row from a row template, as picking a template in the menu next to New
does: the cells and the page of the template, then `--cell` and `--doc` over them. The template's page is
copied as Markdown, so what Markdown cannot hold is lost. A text, number, URL, checkbox, select, multi select
or date cell is copied; a template with another kind of cell is refused. `db row add` without `--template`
makes an empty row, as "Empty row" does, also when the database has a default template.

    appf db row add QA/Bugs --template 'Bug report' --cell 'Title=Crash on start'

`--reminder 'Field name=WHEN'` sets a reminder on a date cell, as the reminder menu of a date in the
AppFlowy desktop app does; the date must be given with `--cell` too. See `db row set` below.

    appf db row add QA/Bugs --cell 'Title=Release' --cell 'Due=2026-12-24T10:00:00+01:00' --reminder 'Due=oneHourBefore'

## appf db template list
Usage: `appf db template list <DB>`.
Lists the row templates of a database: id, name, whether it is the default, whether it has a page, and the
fields it fills, in the order of the menu next to New. A record the web app does not show there (one without
a name, or without a page id) is not listed. `<TEMPLATE>` in the commands below is the name of a template
(case does not matter) or its id; when two templates have the same name, give the id.

    appf db template list QA/Bugs

## appf db template add
Usage: `appf db template add <DB> <NAME> [--cell 'Field name=value']... [--default]`.
Makes a row template, as New template in the menu next to New does. The name is also the primary cell of the
template, as in the web app, so a row made from it starts with this title; a `--cell` for the primary field
is refused. `--cell` fills a text, URL, number, checkbox, select, multi select or date cell: the cells that
`db row add --template` copies. A select cell takes the names or ids of options, a date cell one day
(`2026-12-24`): a template keeps no time and no end of a date. A cell without a value and a cell of another
type (person, relation, time, checklist, media) are refused; set those in the web app with Edit, in the menu
of the template. `--default` also makes it the default template. Two templates may have the same name.

The template starts without a page. appf cannot write the page of a template: the web app keeps it in a
hidden row of the database that only its live connection makes. Open Edit in the web app to write the page;
`db row add --template` then copies it.

    appf db template add QA/Bugs 'Bug report' --cell 'Status=Open' --cell 'Points=3' --default

## appf db template duplicate
Usage: `appf db template duplicate <DB> <TEMPLATE>`.
Copies a template as `NAME (Copy)`, right after it in the list, as Duplicate in the menu of a template does:
the same cells, icon and cover, with the new name in the primary cell. The copy is not the default. A template
with a page is refused, for the reason given under `db template add`; duplicate that one in the web app.

    appf db template duplicate QA/Bugs 'Bug report'

## appf db template rename
Usage: `appf db template rename <DB> <TEMPLATE> <NEW_NAME>`.
Renames a template, as the web app does: the new name goes into the name of the template and into its primary
cell, so a row made from it starts with the new title. The cells, the page, the icon, the cover and the place
in the list stay, and a default template stays the default. Two templates may have the same name. A name the
template already has writes nothing.

    appf db template rename QA/Bugs 'Bug report' 'Defect'

## appf db template default
Usage: `appf db template default <DB> <TEMPLATE>`, or `appf db template default <DB> --clear`.
Sets the default template, as Set as default does: New in the web app then starts a row from it. `--clear`
leaves the database without a default, as Clear default does. `db row add` without `--template` makes an
empty row either way.

    appf db template default QA/Bugs 'Bug report'
    appf db template default QA/Bugs --clear

## appf db template rm
Usage: `appf db template rm <DB> <TEMPLATE> --yes`.
Deletes a template, as Delete in the menu of a template does. Rows made from it stay. When it was the default,
the database has no default afterwards. Without `--yes` the command only says what it would delete.

    appf db template rm QA/Bugs 'Bug report (Copy)' --yes

How the templates are stored: in `metas` of the database collab, as the web and desktop apps store them. The
list `row_templates` holds every record and gives the order; a changed template also has a record of its own
under `row_template_v2:<id>` (the text `null` when deleted), and `row_templates_projection_sha256` holds the
SHA-256 of the list. When that fingerprint does not match the list, an older app wrote the list last and the
list alone counts. appf reads and writes all three as the web app does.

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
`--doc TEXT` or `--doc-file F` replaces the whole body of the row: appf adds the new text, read as
`appf doc append` reads it, then removes the blocks that were there. The text and its mentions are
read before the row is written, so a refused mention changes no row. Without `--doc`, or with a `--doc`
that is empty or holds only spaces, tabs and line breaks, the body stays.
When that fails, running the same upsert again replaces the body again.

    appf db row upsert QA/Bugs --key bug-1 --cell 'Title=Crash on start'

## appf db row set
Changes cells of an existing row. Written through the collab, like the web app does.
Nothing is written when one value is wrong. Select cells need an existing option name.
The values are those of `db row add`. An empty value clears the cell, a date too (`Due=`).
A checklist list replaces the whole checklist: a task not marked as done is unticked. To change single
tasks, give an object with one or more of `add`, `remove`, `check` and `uncheck`:
`Tasks={"check":["a"],"add":["c"]}`.
Tasks may share a name, as in the web app: a list keeps every task, and `add` always adds a new task.
A list given again keeps the tasks of each name in order, with their ids. `check`, `uncheck` and
`remove` of a name two or more tasks share are refused, and nothing is written: give the whole list instead.
A date replaces the start, the end and the shown time of the cell; its reminder stays and moves with the
date: appf works out the option from the old date and the reminder's time, and sets the time for the new
date. A time that matches no option keeps its distance to the date. An empty date (`Due=`) removes the
reminder too.

    appf db row set QA/Bugs a0000007-0000-4000-8000-000000000007 --cell 'Done=true'

`--reminder 'Field name=WHEN'` sets a reminder on a date cell, as the reminder menu of a date in the
AppFlowy desktop app does; repeat it for more date cells. It may come alone, without `--cell`.
WHEN is one of the desktop app's options:

| WHEN | the reminder goes off |
|---|---|
| `atTimeOfEvent`, `fiveMinsBefore`, `tenMinsBefore`, `fifteenMinsBefore`, `thirtyMinsBefore`, `oneHourBefore`, `twoHoursBefore` | that long before the date; the date needs a time |
| `onDayOfEvent` | at 9:00 on the day of the date |
| `oneDayBefore`, `twoDaysBefore`, `oneWeekBefore` | at 9:00, 1, 2 or 7 days before |
| `none` | never: the reminder is removed |

9:00 and the day are those of the time zone of the computer that runs appf, as the desktop app uses its own.
The day of a date without a time is that date. appf computes 9:00 as the desktop app computes it: a
fixed number of hours from midnight of that day (9 hours later, or 15 hours, 1 day 15 hours or 6 days
15 hours before). So when summer time starts or ends between the date and the reminder, the reminder
goes off at 8:00 or 10:00, in the desktop app too.
A cell without a date, or a timed option on a date without a time, is refused and nothing is written.
appf does two things, as the desktop app does:
- It writes a new reminder id into the cell (`reminder_id`). The web app then shows a clock icon in the cell.
- It adds the reminder to your own reminders: the list in the server's `UserAwareness` collab of your
  account in this workspace. The desktop app reads that list, shows the reminder in its notification
  center and notifies you at that time. The web app has no reminders and does not notify.

A reminder is private: other members see the clock icon but get no reminder. When the cell already links
one of your reminders, appf moves that one; when it links someone else's, the cell gets a new one of
yours and theirs stays in their list; appf says so in its output. `none` removes yours from your list
and the id from the cell; on a cell without a reminder it changes nothing.
appf removes or moves a reminder in your list before it changes the cell, and adds a new one after it.
When your reminders cannot be changed before the cell, nothing is written; run the same command again.
When the row and its cells are written but a new reminder is not, the error says so and gives the
`appf db row set ... --reminder` command that sets it; `db row add` must not be run again.
`db row upsert` moves and removes reminders with the date as `db row set` does, but has no `--reminder`.

    appf db row set QA/Bugs a0000007-0000-4000-8000-000000000007 --reminder 'Due=oneDayBefore'
    appf db row set QA/Bugs a0000007-0000-4000-8000-000000000007 --reminder 'Due=none'

## appf db row rm
Deletes rows the way the web app does: hidden in every view.
Needs `--yes`. Without it, appf lists the rows it would delete and ends with an error. The list shows
the id, the primary cell and up to three other filled cells of each row. An unticked checkbox and an
empty checklist do not count as filled.

    appf db row rm QA/Bugs a0000007-0000-4000-8000-000000000007 --yes

## appf db row move
Moves a row just above (`--before ROW`) or below (`--after ROW`) another row, as dragging it in the web
app does. Only the order of the view you name changes; the other views keep theirs. A view that is
sorted shows its rows by the sort, so the new order shows only after the sort is removed.

    appf db row move QA/Bugs/Grid a0000007-0000-4000-8000-000000000007 --before a0000001-0000-4000-8000-000000000001

## appf db row duplicate
Copies a row as the row menu's Duplicate does: the cells, the icon, the cover and the document. The copy
keeps the name, has a new id and goes just below the row in every view that has it. Created by and
edited by are those of the copy.

    appf db row duplicate QA/Bugs a0000007-0000-4000-8000-000000000007

## appf db row icon, cover
Set or remove the icon and the cover of a row, as "Add icon" and "Add cover" do when the row is open.
An icon is one emoji. A cover is a colour, a gradient or an image, with the names of `page cover`.
`--media FIELD` takes an image of the row's media field, as "Set as cover" in the menu of a file of the cell does;
`--name` picks the file when the cell holds more than one image. `--position` sets which part of an image cover
shows, from 0 (its top) to 100 (its bottom), as dragging the cover of a gallery card after "Reposition" does; given
alone, it moves the cover the row has. The middle, 50, is where a new cover starts.

    appf db row icon QA/Bugs a0000007-0000-4000-8000-000000000007 🐞
    appf db row icon QA/Bugs a0000007-0000-4000-8000-000000000007 --remove
    appf db row cover QA/Bugs a0000007-0000-4000-8000-000000000007 aqua
    appf db row cover QA/Bugs a0000007-0000-4000-8000-000000000007 --file shot.png
    appf db row cover QA/Bugs a0000007-0000-4000-8000-000000000007 --media Screenshots --name crash.png
    appf db row cover QA/Bugs a0000007-0000-4000-8000-000000000007 --position 20
    appf db row cover QA/Bugs a0000007-0000-4000-8000-000000000007 --remove

## appf db row favorite
Adds a row to the Favorites of the sidebar, as the star at the top right of an open row does, or takes it
out with `--remove`. The favorite is the page of the row, named after its primary cell when it is added; a
later change of that cell does not rename it. `appf page favorites` lists it by that name, with the id of
the row's page, which `appf doc get` reads.

    appf db row favorite QA/Bugs a0000007-0000-4000-8000-000000000007
    appf db row favorite QA/Bugs a0000007-0000-4000-8000-000000000007 --remove

## appf db row comment
The comments of a row: the ones under the fields when a row is open in the web app (the
"Comments" part with "Add a comment..."). They are kept in the row itself, so the web app shows a
change at once, also in a row that is open. The comments on a piece of text of the row's body are
another kind: see `appf doc comment` with `row:<ROW_ID>`.

    appf db row comment list <DB> <ROW_ID> [--show open|resolved|all]
    appf db row comment add <DB> <ROW_ID> [TEXT] [--file F]...
    appf db row comment reply <DB> <ROW_ID> <COMMENT_ID> [TEXT] [--file F]...
    appf db row comment resolve <DB> <ROW_ID> <COMMENT_ID> [--reopen]
    appf db row comment edit <DB> <ROW_ID> <COMMENT_ID> <TEXT>
    appf db row comment react <DB> <ROW_ID> <COMMENT_ID> <EMOJI> [--remove]
    appf db row comment file <DB> <ROW_ID> <COMMENT_ID> [NAME] [-o LOCAL_FILE] [--force]
    appf db row comment delete <DB> <ROW_ID> <COMMENT_ID> --yes

    appf db row comment add QA/Bugs a0000007-0000-4000-8000-000000000007 "Seen on Windows too."
    appf db row comment add QA/Bugs a0000007-0000-4000-8000-000000000007 "Ask @[Ada](person:ada@example.com)" --file log.txt
    appf db row comment file QA/Bugs a0000007-0000-4000-8000-000000000007 0f9e5c1a-... log.txt -o log.txt
    appf db row comment list QA/Bugs a0000007-0000-4000-8000-000000000007
    appf db row comment reply QA/Bugs a0000007-0000-4000-8000-000000000007 0f9e5c1a-... "Fixed in 0.2."
    appf db row comment react QA/Bugs a0000007-0000-4000-8000-000000000007 0f9e5c1a-... 👍
    appf db row comment resolve QA/Bugs a0000007-0000-4000-8000-000000000007 0f9e5c1a-...

- `list` shows the threads as the row page does: the oldest first, each with its replies under it,
  oldest first. It shows the id, the state (`open`, `resolved`, or `reply`), the author, the time
  (`YYYY-MM-DD HH:mm` in the time zone of this computer), the text and the reactions with their
  counts. `(edited)` follows the time when the comment changed after it was written; as in the web
  app, a resolve or a reaction counts as a change. A mention shows as `@Name`, a file as `[file: NAME]`.
  `--show` picks the threads: the row page shows the open ones (the default), the Feed view all.
  With `--json` it prints the comments as they are stored, in the same order, with `attachments` as a list.
- `add` and `reply` write as you. `@[Ada](person:WHO)` mentions a member by name, email or id; it
  is stored as the web app's @ picker stores it, `@[NAME](PERSON_ID)` with the member's name (or the
  email when the name is empty). `edit` takes it too. A name that is no member's, or that two members
  share, is refused. As in the web app, the people mentioned, and the others in a thread you
  reply to, are told through the server's notification call.
- `--file` attaches a local file; give it again for more. As in the web app, each file is uploaded to
  the file storage of the database's first view, and a comment may hold only files, no text.
- `reply` to a reply goes into the same thread. A resolved thread takes no reply: open it with
  `resolve --reopen` first.
- `resolve` takes the first comment of a thread; a reply is refused. A resolved thread no longer shows
  on the row page; the Feed view and `list --show resolved` show it.
- `edit` and `delete` take only your own comments, as in the web app.
- `react` adds your reaction; `--remove` takes it off. The web app's emoji picker gives any emoji.
- `delete` needs `--yes`. Without it, appf lists the comment and its replies and ends with an error.
  Deleting the first comment of a thread deletes its replies too. Nothing keeps a copy to restore.
- `file` shows the files of a comment with their links. With `-o` it saves one: name it by its
  name or id when the comment holds more than one. It refuses to overwrite a local file unless
  `--force`. The web app downloads a file when you click it.

A field id may start with `-`, as about one id in 64 does. Give it as it is wherever a field goes, `--` is
not needed: `appf db field rm QA/Bugs -a1B2c --yes`, `appf db field move QA/Bugs Note --before -a1B2c`.
A list of fields or options at the end of a command (`db sort add`, `db sort rm`, `db form require`,
`db form optional`, `db field option rm`) is the exception: put `--` before the list when an id in it
starts with `-`, and the options before `--`: `appf db field option rm QA/Bugs Status --yes -- -x1Fa`.

## appf db field add
Adds a field. Types: text, number, date, select, multiselect, checkbox, url, checklist, formula, relation,
rollup, person, media, time, created-time, edited-time, created-by, edited-by, summary, translate.
A summary or translate field shows what the server wrote in it; appf does not ask the AI for a text.
A relation is one-way unless you give `--two-way`; see [Two-way relations](#two-way-relations).
A new field goes last. `--before FIELD` or `--after FIELD` puts it next to that field in every view that
shows both, as Insert left and Insert right of the column menu do, also left of the primary field.

    appf db field add QA/Bugs Count --type number
    appf db field add QA/Bugs Remarks --after Title
    appf db field add QA/Orders Total --type formula --formula 'prop("Price") * prop("Amount")'
    appf db field add QA/Orders Items --type relation --relation QA/Products
    appf db field add QA/Orders Weight --type rollup --through Items --target Grams --calculate sum

| Setting | For | Value |
|---|---|---|
| `--formula` | formula | See [Formulas](#formulas). Checked before anything is written. |
| `--number-format` | number, formula | `number`, `percent` or a currency such as `usd`, `eur`, `gbp` |
| `--date-format` | date, created-time, edited-time | `month-day-year`, `year-month-day`, `iso`, `friendly`, `day-month-year` |
| `--time-format` | date, created-time, edited-time | `12` or `24` |
| `--relation` | relation | The database it links to |
| `--limit` | relation | `one` or `none`: "Limit" in the menu of the field, One page or No limit |
| `--two-way`, `--reciprocal-name` | relation | Makes the relation two-way, with a field of that name in the other database |
| `--through`, `--target` | rollup | A relation field here, and a field of the related database |
| `--calculate` | rollup | `count`, `count-empty`, `count-filled`, `count-unique`, `count-value`, `count-checked`, `count-unchecked`, `percent-empty`, `percent-filled`, `percent-value`, `percent-checked`, `percent-unchecked`, `sum`, `average`, `median`, `min`, `max`, `range`, `mode`, `earliest`, `latest`, `date-range` |
| `--option` | rollup | The option that `count-value` and `percent-value` count |
| `--show-as` | rollup | `value`, `list` or `unique` |
| `--display` | rollup | `number`, `bar` or `ring`: "Show as" in the menu of the field |
| `--display-color` | rollup | The color of the bar or ring: `default`, `mauve`, `lavender`, `lilac`, `mallow`, `camellia`, `rose`, `papaya`, `mango`, `lemon`, `olive`, `grass`, `jade`, `azure`, `iron` |
| `--language` | translate | `english`, `german`, `french`, `spanish`, `portuguese`, `hindi`, `arabic`, `simplified-chinese`, `traditional-chinese` |
| `--file-names` | media | `show` or `hide`: "Show file names" in the menu of the field. A new media field hides them, as in the web app |

`--date-format` and `--time-format` are stored under the keys the web app reads (`date_format_v2`,
`time_format_v2`) and under the older keys (`date_format`, `time_format`) that the server and the desktop app read.

`--display bar`, `--display ring` and `--display-color` are for a rollup that works out a number. A rollup that shows a
list or a date (`earliest`, `latest`, `date-range`) takes none of them, and one that becomes such a rollup goes back to
`number`, as in the web app. appf does not set "Show number" and "Divide by" of that menu.

`--limit one` does not touch the links that are there: a row that links two rows keeps both until its cell is set again,
as in the web app. On a two-way relation appf also tells the field on the other side, which keeps the limit as
`target_limit`. Each side has a limit of its own.

## appf db field set
Usage: `appf db field set <DB> <FIELD> <SETTINGS>`.
Changes the settings in the table above. A setting you leave out stays. `appf db fields` shows them.
When the field name is not known, the error lists the fields in the order of the view's columns.

    appf db field set QA/Orders Total --formula 'round(prop("Price") * 1.19, 2)' --number-format eur
    appf db field set QA/Bugs Screenshots --file-names show
    appf db field set QA/Orders Items --limit one
    appf db field set QA/Orders 'Paid %' --display ring --display-color grass

### Two-way relations
`--two-way` does what the "Two-way relation" switch of a relation field does in the web app. The related
database gets a relation field that links back: `--reciprocal-name` names it, and without it the field gets the
name of the relation field. It shows in every view of that database. Each side names the other in its settings
(`is_two_way`, `reciprocal_field_id`), as `appf db fields --json` shows, and from then on a link set on one side
with `db row set` shows on the other.

    appf db field add QA/Orders Items --type relation --relation QA/Products --two-way --reciprocal-name 'Ordered in'
    appf db field set QA/Orders Items --two-way
    appf db field set QA/Orders Items --one-way --yes

- `field add ... --two-way` makes both fields. `field set ... --two-way` turns an existing one-way relation
  two-way and copies its links: each linked row of the other database links back to the rows that link it.
- On a relation that is two-way already, `--two-way` changes nothing. With `--reciprocal-name` it renames the
  field on the other side.
- A database may relate to itself. Its two fields are in the same database, so give the second one another name
  with `--reciprocal-name`; appf refuses a name that a field of the other database has already.
- `--one-way` does what turning the switch off does: it deletes the field on the other side, with the links it
  holds, and the relation field keeps its own links. It needs `--yes`. Without it, appf says which field it would
  delete and ends with an error. appf deletes that field only when it is a relation to this database that
  links back to this field; otherwise it keeps it, makes the relation one-way and says why
  (`kept_because` with `--json`).
- `--two-way` and `--one-way` take no other setting. To link a two-way relation to another database, make it
  one-way first, then give `--relation`, then `--two-way`. `db field type` refuses a two-way relation in the same
  way.
- appf writes the field on the other side first, then the links, then the relation field. If it stops in
  between, the error names the field it made; delete it with `appf db field rm` and run the command again.

## appf db field type
Usage: `appf db field type <DB> <FIELD> <NEW_TYPE> [SETTINGS]`.
Changes the type of a field and converts its cells. A cell that does not fit the new type becomes empty.
A change from text, a checkbox, a checklist or a formula to a select type makes an option for each text. Change a
number or a date to text first, then to a select type. The primary field stays text.

    appf db field type QA/Bugs Severity select

## appf db field hide, show
Usage: `appf db field hide <DB> <FIELD> [--all-views]`.
Hides a field in the view that `<DB>` names, or shows it again. The cells stay.

    appf db field hide QA/Bugs Remarks

## appf db field move, width, wrap
Usage: `appf db field move <VIEW> <FIELD> --before FIELD | --after FIELD`, `appf db field width <VIEW> <FIELD> <PIXELS>`,
`appf db field wrap <VIEW> <FIELD> on|off`.
Change the column of a field in one view, as the header of a grid does: `move` drags it left or right, `width`
drags its edge, `wrap` is "Wrap text" in its menu. The other views keep theirs. As in the web app, a field may go
left of the primary field, and the primary field may move too.
A column is at least 50 pixels wide; a new one is 150. `db view fields` shows them.

    appf db field move QA/Bugs/Grid Owner --after Title
    appf db field width QA/Bugs/Grid Remarks 320
    appf db field wrap QA/Bugs/Grid Remarks on

## appf db field duplicate
Usage: `appf db field duplicate <DB> <FIELD> [--name NAME]`.
Makes a copy of a field next to it, with its settings and cells.

    appf db field duplicate QA/Bugs Severity --name 'Old severity'

## appf db field clear
Usage: `appf db field clear <DB> <FIELD> --yes`.
Empties every cell of a field for good, as Clear cells of the column menu does: the cell goes out of each row.
The field stays. Needs `--yes`. Without it, appf says how many rows it would touch and ends with an error.

    appf db field clear QA/Bugs Remarks --yes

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

## appf db field option list, move, rename, color, rm
Usage: `appf db field option list <DB> <FIELD>`,
`appf db field option move <DB> <FIELD> <OPTION> (--before OPTION | --after OPTION | --first | --last)`,
`appf db field option rename <DB> <FIELD> <OPTION> <NEW_NAME>`,
`appf db field option color <DB> <FIELD> <OPTION> <COLOR>`,
`appf db field option rm <DB> <FIELD> <OPTION>... [--yes]`.
What the option menu of a select or multi select field does in the web app. An OPTION is its id, or its name in
any case; an id wins over a name. Two options of one name need the id.

`list` shows each option in its order, with its id and colour.
`move` changes the order of the options. A board grouped by the field moves the column of the option too, next to
the same column, so the board shows the new order. (The web app 0.22.6 moves only one of the two: the option menu
the list, a drag on the board the column. `db view column move` moves only the column.) `--first` and `--last` go past the other columns of options; the column
of rows without a value stays where it is.
`rename` keeps the id and the colour, so every cell, column and filter keeps the option. A name another option of
the field has is refused.
`color` sets one of the twenty colours of the option menu: `purple`, `pink`, `light-pink`, `orange`, `yellow`,
`lime`, `green`, `aqua`, `blue`, `cream`, and the ten the menu shows on a paid plan, `mint`, `sky`, `lilac`, `pearl`,
`sunset`, `coral`, `sapphire`, `moss`, `sand`, `charcoal`.
`rm` deletes options, as Delete in the option menu does: the field, every board grouped by it and the filters that
name it lose them, in one change. A cell that held one no longer shows it: the id stays in the stored row, as with
the web app, but names no option, and a new option gets a new id. The rows stay. Needs `--yes`; without it, appf
lists the options and how many cells hold each, and ends with an error.

    appf db field option list QA/Bugs Status
    appf db field option move QA/Bugs Status Blocked --after Open
    appf db field option rename QA/Bugs Status 'Needs review' Review
    appf db field option color QA/Bugs Status Blocked coral
    appf db field option rm QA/Bugs Status Wontfix Duplicate --yes

## appf db filter add, list, rm
Saves a filter in one view, for everyone who opens it. `<VIEW>` is the PATH or id of a view.
A filter is written as for `db rows --filter`. A saved view shows the rows that fit all its filters.
A filter that counts from today, such as `Due is in the past 7 days`, and a filter on a rollup field are refused:
use them with `db rows --filter`. `Due is today` and `Due is this week` can be saved.
`list` shows the ids, and marks a filter without a value, as the web app leaves when you pick none, with
`(no option: has no effect)` or `(no value: has no effect)`: every row passes it. `rm` takes ids, `--field FIELD` or `--all`.

    appf db filter add QA/Bugs 'Status is Open'
    appf db filter add QA/Bugs 'Status is New, Confirmed'
    appf db filter list QA/Bugs
    appf db filter rm QA/Bugs --field Status

## appf db sort add, list, rm
Saves sorts in one view. A field that is sorted already gets the new direction. `rm` takes fields or `--all`.

    appf db sort add QA/Bugs 'Found desc' Title
    appf db sort rm QA/Bugs Title

## appf db form list, require, optional
Shows the questions of a form view, makes questions required, or makes them optional again.
The web app then does not send a form with an empty required question. `db row add` does not look at this.

    appf db form require QA/Signup Name Email

## appf db view list
Shows the views of a database in the order of the tabs above it in the web app: their number, id, layout and name.
`<DB>` is the database page, one of its views, or the database id.
A database inside a document (a grid, board, ... block) has its own tabs: name the block's database or one of its
views, and appf lists the tabs of that block. Given only the id of a database that is inside documents, appf lists
all its views without an order.

    appf db view list QA/Bugs

## appf db view add
Usage: `appf db view add <DB> --layout <LAYOUT> [--name NAME]`.
Adds a view as the last tab, as the "+" next to the tabs does. The layouts are those of that menu: `grid`, `board`,
`calendar`, `timeline`, `dashboard`, `chart`, `form`, `list`, `gallery` and `feed`. Without `--name` the tab is
called by its layout, and a form "Form builder". appf prints the id of the new view.
The server sets the view up as for the web app: a board is grouped by a select field, a calendar and a timeline
use a date field. When the database has none, the server adds a select field "Status" or a date field "Date".
A form gets a "Responses" grid next to it and a "Respondent" person field.
For a database inside a document, the view becomes a tab of that block, as the "+" of the block does.

    appf db view add QA/Bugs --layout board --name 'By status'

`add`, `duplicate`, `move` and `rm` change the tab list in the data of that block, so on one computer they wait for
each other and for the `appf doc` commands that change settings of the same page:
[commands at the same time](../appf-doc/COMMANDS.md#commands-at-the-same-time).

## appf db view rename, duplicate, move, rm
`rename <VIEW> <NAME>` gives a tab a new name. `duplicate <VIEW> [--name NAME]` copies a view with its settings,
filters and sorts; as in the web app, the copy goes just before it and is called `<name> (Copy)`. A dashboard is not
copied. In a database shared with you, a copy needs full access. `move <VIEW> --after <OTHER>` or `move <VIEW> --first` puts a tab in another place.
`rm <VIEW> --yes` deletes a view: it goes to the trash and leaves the database. The rows and the other views stay.
Without `--yes`, appf says what it would delete. The only view of a database is not deleted: trash the page.
`<VIEW>` is named as for `db filter`. The tabs of a database inside a document are those of its block: appf keeps
the block's list of tabs in step, so the web app shows the change. Moving such a tab changes only the block.

    appf db view rename 'QA/Bugs/By status' Status
    appf db view move QA/Bugs/Status --first
    appf db view rm QA/Bugs/Status --yes

## appf db view group
Usage: `appf db view group <VIEW> [--by FIELD | --none] [--date-groups CONDITION] [--range START END INTERVAL |
--exact-values] [--descending | --ascending] [--hide GROUP]... [--show GROUP]...
[--hide-empty | --show-empty] [--color-columns | --no-color-columns] [--color GROUP=COLOR]...
[--collapse-hidden | --expand-hidden] [--calculate CALCULATION [--of FIELD]]`.
Shows how a view groups its rows: the field, each group and whether it shows. The options change it, as
"Group" in the settings of a view does. A board is grouped by a select, multi select or checkbox field, the fields
the web app offers, and is always grouped. A grid, a list, a gallery and a timeline are also grouped by a text,
number, URL, date, relation, person, created by or last edited by field, and `--none` takes their grouping away.
Every group of the new field shows. A group is an option of the field, `No <field>` for the rows without a value,
or `Checked` and `Unchecked` for a checkbox. Hiding `No <field>` also hides that column of a board.
`--hide-empty` hides the groups without rows; a grid, a list, a gallery and a timeline hide them unless
`--show-empty` is given.

The groups of a text, URL, date, relation or person field are the values of the cells. The web app lists them when
it opens the view; `--hide` takes the value itself, such as the text of a cell. A number is grouped in ranges, at
first of 10 from 0 to 100, with one group below and one above. `--hide 10-20` names a range, with a plain hyphen;
a range the view does not have is refused. `--range` sets the Start, End and Interval of
"Group numbers by > Range": the last range ends at End, and the web app allows at most 1000 ranges.
`--exact-values` makes one group of each value, as "Exact value" does. `--descending` lists the groups of a number
from the highest down, `--ascending` from the lowest up. Hidden groups that stay keep hidden. `--date-groups` sets how a
grouping by a date groups the rows: `relative` (the default), `day`, `week`,
`month` or `year`.

The other options belong to a board: those of "Color columns" in the settings and of the menu of a column.
`--color-columns` tints each column with the colour of its option. `--color` gives an option one of the ten colours
of the column menu: `purple`, `pink`, `light-pink`, `orange`, `yellow`, `lime`, `green`, `aqua`, `blue`, `cream`.
That colour belongs to the option, so it shows in every view. `--collapse-hidden` folds the section of hidden groups
to a strip, `--expand-hidden` opens it. `--calculate` sets what the head of every column shows: `count` for the
cards, or a calculation of `db field add --calculate` with the field `--of` names, among those the menu offers for
that kind of field.

    appf db view group QA/Bugs/Status --by Status --hide 'No Status' --hide Closed
    appf db view group QA/Bugs/Status --color-columns --color Open=green --calculate sum --of Points
    appf db view group QA/Bugs/Grid --by Found --date-groups month
    appf db view group QA/Bugs/Grid --by Points --range 0 50 5 --descending
    appf db view group QA/Bugs/Grid --none

## appf db view column move, rename, rm
Usage: `appf db view column move <BOARD> <COLUMN> (--before COLUMN | --after COLUMN | --first | --last)`,
`appf db view column rename <BOARD> <COLUMN> <NAME>`, `appf db view column rm <BOARD> <COLUMN> [--yes]`.
What dragging the header of a board column, and Rename and Delete in its menu, do. A column is named as in
`db view group`.
`move` changes the order of the columns of this board only: the options of the field and the other boards keep
theirs. Every column can move, also a hidden one and the one of rows without a value. To change the order of the options
too, use `db field option move`.
`rename` renames the option of a select or multi select field, so the new name shows in every view; the column of
rows without a value and the columns of a checkbox have no name of their own.
`rm` deletes the rows of the cards in the column: the rows the board shows there, after its filters, and a row of a
multi select field also when it is in other columns. The column of an option also takes the option away from the
field, from every board grouped by it and from the filters that name it. The column of rows without a value and
the columns of a checkbox stay; only their rows go. Without `--yes` it lists the rows and deletes nothing.

    appf db view column move QA/Bugs/Status Blocked --first
    appf db view column rename QA/Bugs/Status Open 'To triage'
    appf db view column rm QA/Bugs/Status Wontfix --yes

## appf db view fields
Usage: `appf db view fields <VIEW>`.
Shows the fields of a view in its order, as the web app shows them: whether each shows, its width, whether its text
wraps, and the calculation at the foot of a grid with its value.

    appf db view fields QA/Bugs/Grid

## appf db view calc
Usage: `appf db view calc <VIEW> <FIELD> <CALCULATION>`.
Sets what the foot of a grid shows under a field, as its "Calculate" menu does. `none` takes it away. Each view
has its own. Every field takes `count`, `count-empty` and `count-filled`; a number, or a formula that gives a
number, also `sum`, `average`, `min`, `max` and `median`. A checkbox takes `count-checked` and `count-unchecked`,
a checklist `count-completed` and `count-uncompleted` instead of the empty and filled counts.
The value counts the rows the filters of the view keep. appf works it out and prints it; `db view fields` works it
out again. The web app stores the value it shows and writes it again when it opens the grid. appf stores its value when it
sets a calculation; `--json` of `db view fields` has the stored one as `stored_value`.
The web app 0.22.6 shows "Something went wrong" when it opens a grid with an `average`, `min`, `max` or `median`
at its foot, also one it set itself. appf says so in a note. Another calculation, or `none`, makes the grid open again.

    appf db view calc QA/Bugs/Grid Points sum
    appf db view calc QA/Bugs/Grid Done count-checked
    appf db view calc QA/Bugs/Grid Points none

## appf db view layout
Usage: `appf db view layout <VIEW> <LAYOUT>`.
Turns a view into a `grid`, `board`, `calendar`, `timeline`, `list`, `gallery` or `feed`, as "Layout" in the
settings of a view does. The rows, filters and sorts stay. As in the web app, a board is grouped by the first select,
multi select or checkbox field when it has no such grouping, and a calendar or a timeline uses its date field from
before or the first date field. When there is none, appf adds a date field "Date" to the database. A board that
becomes a grid or a feed, and a list that becomes a calendar or another layout, lose their groups. appf does not
turn a view into or out of a form, a chart or a dashboard: add one of those with `db view add`.

    appf db view layout QA/Bugs/Grid board

## appf db view calendar
Usage: `appf db view calendar <VIEW> [--week-starts sunday|monday] [--show RANGE]`.
Shows or changes how a calendar shows its rows: the first day of the week, from "Calendar settings", and what it
shows, from the menu next to its title: `month`, `week`, `day` or a number of days from 1 to 8.
Without `--week-starts` each person sees the first day of their own settings.

    appf db view calendar QA/Bugs/Calendar --week-starts monday --show 3

## appf db view timeline
Usage: `appf db view timeline <VIEW> [OPTIONS]`.
Shows or changes the "Timeline settings" of a timeline and its zoom.

| Option | Sets |
|---|---|
| `--zoom` | `hours`, `day`, `week`, `bi-week`, `month`, `quarter` or `year` |
| `--week-starts` | `sunday` or `monday` |
| `--show-table`, `--hide-table` | The table next to the bars |
| `--table-field FIELD`..., `--no-table-fields` | The fields the table shows after the name, in the order of the view |
| `--progress FIELD`, `--no-progress` | A number field that fills each bar, as a percent |
| `--dependencies FIELD`, `--no-dependencies` | A relation field to rows of the same database that links the bars |
| `--set-up-dependencies` | What Set up dependencies does: makes the two-way relation fields "Blocked by" and "Blocking", draws the dependencies with "Blocked by" and adds both to the table. A database that already has a two-way relation to itself keeps it and no field is added; a timeline that already draws its dependencies stays as it is |
| `--field-lists` | `blocked-by`: the field lists the rows a row waits for; `blocking`: the rows that wait for it |
| `--shift` | When a bar moves, the bars that depend on it move `overlap-only`, `keep-gap` or `never` |
| `--avoid-weekends`, `--count-weekends` | Whether a shifted bar skips Saturdays and Sundays |

A row is linked with `db row set ... --cell "Blocked by=Other row"`; the other row then lists it under "Blocking".
`db view group` groups a timeline.

    appf db view timeline QA/Bugs/Timeline --zoom week --progress Progress --dependencies 'Blocked by'

## appf db view dates
Usage: `appf db view dates <VIEW> [--field FIELD] [--end FIELD | --no-end]`.
Shows or changes the field a calendar or a timeline lays its rows on: a date, created time or last edited time
field. A timeline also has an end field, where its bars end; `--no-end` takes it away.

    appf db view dates QA/Bugs/Calendar --field Found
    appf db view dates QA/Bugs/Timeline --field Start --end Due

## Formulas

A formula reads the fields of its row with `prop("Field name")`. appf stores the field ids, so a field can get a
new name later. Texts are in `"..."` or `'...'`; `/* ... */` is a comment.

| Kind | Words |
|---|---|
| Signs | `+ - * / % ^`, `== != < <= > >=`, `and or not` (also `&& \|\| !`), `test ? a : b` |
| Choice | `if(test, a, b)`, `ifs(test, a, test, b, else)`, `empty(x)`, `equal`, `unequal`, `not` |
| Names | `let(name, value, result)`, `lets(name, value, name, value, result)` |
| Text | `length substring contains test match replace replaceAll lower upper trim repeat split join format toNumber` |
| Numbers | `add subtract multiply divide mod pow abs ceil floor round sqrt cbrt exp ln log10 log2 sign min max sum mean median pi e` |
| Written numbers | `formatNumber(number, "commas")`, also `"percent"`, `"humanize"` or a currency, and the number of decimals |
| Dates | `now today date day week month year hour minute dateAdd dateSubtract dateBetween dateRange dateStart dateEnd timestamp fromTimestamp parseDate formatDate` |
| Lists | `at first last slice concat sort reverse unique includes flat`, and with `current` and `index`: `map filter find findIndex some every` |
| Row | `id()` |

`dateAdd`, `dateSubtract` and `dateBetween` take a unit: `"years"`, `"quarters"`, `"months"`, `"weeks"`, `"days"`,
`"hours"`, `"minutes"` or `"seconds"`. `formatDate(date, "YYYY-MM-DD HH:mm")` takes the letters that the web app
takes. `test`, `match`, `replace` and `replaceAll` take regular expressions, without look-around and back-references.

    appf db field add QA/Bugs Age --type formula --formula \
      'let(d, dateBetween(today(), prop("Found"), "days"), if(d == 0, "today", d + " days ago"))'
