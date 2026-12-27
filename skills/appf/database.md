# Databases

`<DB>` is the PATH or view id of a grid, board, calendar or other database page, or a database id.
`appf db list` shows them all.

## Look first

```bash
appf db fields "QA/Bugs"                       # names and types, in the order of the view's columns
appf --json db rows "QA/Bugs" --limit 20       # [{"id": ..., "cells": {"Field": value}}]
appf --json db row get "QA/Bugs" <ROW_ID>      # every cell and the row's body as Markdown, in "doc"
```

Read the fields before you write a cell: the name must match exactly, upper and lower case too.
When two fields have the same name, give the field id from `db fields`: a name means the first of them in
that order. A row is named by its id, never by its title; `db rows` lists the ids.

Filter and sort with `db rows`, not with `jq`:

```bash
appf --json db rows "QA/Bugs" --filter 'Status is Open' --filter 'Found after 2026-12-01' --sort 'Found desc'
```

| Field | Conditions in a filter |
|---|---|
| text, url, select | `is`, `is not`, `contains`, `is empty`, `is not empty`; text also `starts with`, `ends with` |
| number, time | `=`, `!=`, `>`, `>=`, `<`, `<=` |
| checkbox, checklist | `is checked`, `is unchecked`; `is complete`, `is incomplete` |
| date | `on`, `before`, `after` and a date or `today`; `is this week`; `is in the past 7 days`; `between A and B` |
| person, relation | `contains`, `does not contain` |

A filter date takes no time zone. All filters must fit; `--any` keeps a row that fits one. `--search TEXT` looks in every cell. `--as-view` uses the
filters and sorts saved in the view. An error names the conditions that the field takes.

Formula and rollup fields are worked out in `cells`. One that does not work is in `cell_errors` of the row.
A currency or percent number cell reads as the web app shows it (`$10,000`, not `$10,000.00`). A count rollup of a
row with no linked rows is `"0"`; a percent rollup of it is `""`.

In `jq`, an empty cell can be `""`, `null` or missing, and `test` fails on `null`. For "contains", guard it:
`select((.cells.Title // "") | test("login"; "i"))`. A date cell is an object with `start`, which is
`null` on a cleared date. The table without `--json` shows a date as the web app does, in the format of its
field and the time zone of this computer; read `start` from `--json`, not the table.

## Write rows

| To do this | Run |
|---|---|
| Add a row | `db row add` |
| Change a row you have the id of | `db row set` |
| Write the same row again and again from a script | `db row upsert --key KEY` |
| Add a row just above or below another one | `db row add --before ROW_ID` / `--after ROW_ID` |
| Change the order of the rows in one view | `db row move <VIEW> <ROW_ID> --before ROW` |
| Copy a row, just below it | `db row duplicate` |
| Start a row from a row template (the menu next to New) | `db row add --template NAME` |
| Make, copy, rename, delete a row template, or set the default one | `db template add` / `duplicate` / `rename` / `rm --yes` / `default` |
| Give a row an icon (one emoji) or a cover | `db row icon`, `db row cover` (`--remove` takes it away) |

```bash
appf db row add "QA/Bugs" --cell 'Title=Crash on start' --cell 'Tags=ui,startup' --doc-file notes.md
appf db row set "QA/Bugs" <ROW_ID> --cell 'Done=true'
appf db row upsert "QA/Bugs" --key crash-on-start --cell 'Title=Crash on start'
```

A row template has a name, which is also its primary cell, and the cells it fills:
`appf db template add "QA/Bugs" 'Bug report' --cell 'Status=Open' --default`. `db template list` shows the
templates. appf cannot write or copy the page of a template; that is done in the web app (Edit, Duplicate).

`upsert` finds a row by its key, not by its title. A row made with `db row add` or in the app has no
key, so `upsert` makes a second row. To change such a row, find its id and use `set`. An upsert of a
deleted row brings that row back with its old body and its old values in the cells you do not give.

## Cell values

| Field type | Value |
|---|---|
| text, url | As it is. |
| number | Digits, such as `12.5` or `-3`. No currency or percent sign, and no thousands separator. |
| checkbox | `true` or `false` |
| select | One option name, exact. |
| multiselect | `ui,startup`. It replaces the whole selection. |
| date | `2026-12-24` |
| date, at the midnight of a time zone | `2026-12-24+08:00`, or `2026-12-24Z` for UTC. It shows no time. |
| date with a time | `2026-12-24T10:00:00+01:00` |
| date range | `{"start":"2026-12-24T10:00:00+01:00","end":"2026-12-24T11:00:00+01:00"}` |
| checklist | `first task,second task`, or `["first task",{"name":"second task","done":true}]` |

- **Date:** write the offset of the user's time zone, and ask for the zone when you do not know it. A
  time without an offset is stored as UTC. A date alone is stored as noon UTC; east of UTC+11, write the
  offset after it (`2026-12-24+13:00`) to keep the day. The web app stores a picked day like that too. A date that does not exist, such as `2026-02-31`, is accepted and
  moves to the next month.
- **`... was created, but these cells are not set`** after `db row add`: the row exists. Run the
  `db row set` command from the message. A second `add` makes a second row.
- **Change a checklist:**
  `db row set ... --cell 'Steps={"check":["first task"],"add":["third task"]}'`, also `uncheck` and
  `remove`. `db row upsert` takes this too, for a row that exists. A plain list replaces every task
  and clears the ticks. Tasks may share a name: a list keeps both, and `add` always adds a new task.
  `check`, `uncheck` or `remove` of a name two tasks share is refused; write the whole list then.
- **Empty a cell:** `--cell 'Due='`. A checkbox becomes `false`.
- **Reminder on a date:** `db row set ... --reminder 'Due=oneDayBefore'` (or with `db row add` and the
  date in `--cell`); `--reminder 'Due=none'` removes it. Options: `atTimeOfEvent`, `fiveMinsBefore`,
  `tenMinsBefore`, `fifteenMinsBefore`, `thirtyMinsBefore`, `oneHourBefore`, `twoHoursBefore` (the date
  needs a time), `onDayOfEvent`, `oneDayBefore`, `twoDaysBefore`, `oneWeekBefore` (at 9:00 local time, computed as
  the desktop app computes it, so 8:00 or 10:00 when summer time starts or ends in between).
  The reminder is the user's own: the AppFlowy desktop app notifies them, the web app only shows a clock
  icon in the cell. A new date moves the reminder; an empty date removes it. `db row get` shows it.
  When `db row add` made the row but not the reminder, run the `db row set ... --reminder` command
  from the message, not `add` again.

| More field types | Value |
|---|---|
| relation | Titles or ids of rows of the related database: `Apple,Pear` |
| person | Names, emails or ids of members |
| media | Local files, which appf uploads, or web addresses: `Photos=./shot.png,https://example.com/plan.pdf` |
| time | `1h30m`, `45m` or `08:30` |

Use a JSON list when a name holds a comma: `'Items=["Salt, fine"]'`. Formula, rollup, created and edited fields
cannot be set.

An unknown select option is refused and nothing is written. Use one of the names in the error. Add
an option when the user wants a new one: `appf db field option add "QA/Bugs" Status "Blocked"`.

## The body of a row

`--doc TEXT` or `--doc-file F` sets it when the row is made, read as `doc append` reads Markdown. On a
row that exists, `db row upsert --doc` **replaces the whole body**; without `--doc` the body stays.
If `db row add` says the row was created but its body is not written, run the `doc append` command it
gives; do not add the row again. A row without a body reads as an empty page with `doc get row:<ROW_ID>`. To change a part
of it, use the `doc` commands with `row:<ROW_ID>`, as on any page:
`appf doc append row:<ROW_ID> --file more.md`. See [write.md](write.md).

## Comments on a row

The comments shown when a row is open in the app. `doc comment` is for comments on the text of a page.

```bash
appf db row comment list "QA/Bugs" <ROW_ID>                 # open threads; --show all for resolved too
appf db row comment add "QA/Bugs" <ROW_ID> "Seen on Windows too."
appf db row comment add "QA/Bugs" <ROW_ID> "Ask @[Ada](person:ada@example.com)" --file log.txt
appf db row comment reply "QA/Bugs" <ROW_ID> <COMMENT_ID> "Fixed in 0.2."
appf db row comment file "QA/Bugs" <ROW_ID> <COMMENT_ID> log.txt -o log.txt  # without -o: the links
appf db row comment resolve "QA/Bugs" <ROW_ID> <COMMENT_ID>  # --reopen to open it again
```

`edit` and `delete --yes` work on your own comments only.

## Fields

```bash
appf db field add "QA/Bugs" "Priority" --type select
appf db field option add "QA/Bugs" "Priority" Low High
appf db field option list "QA/Bugs" "Priority"                    # names, ids, colours, in order
appf db field option move "QA/Bugs" "Priority" High --first       # also --last, --before X, --after X
appf db field option rename "QA/Bugs" "Priority" Low Minor        # keeps id and colour: cells keep it
appf db field option color "QA/Bugs" "Priority" High coral
appf db field option rm "QA/Bugs" "Priority" Minor --yes          # without --yes: what goes, how many cells
appf db field rename "QA/Bugs" "Priority" "Urgency"
appf db field add "QA/Orders" "Total" --type formula --formula 'prop("Price") * prop("Amount")'
appf db field set "QA/Orders" "Total" --number-format eur
appf db field add "QA/Orders" "Items" --type relation --relation "QA/Products"
appf db field add "QA/Orders" "Buyers" --type relation --relation "QA/Products" --two-way --reciprocal-name "Bought by"
appf db field set "QA/Orders" "Items" --two-way
appf db field set "QA/Orders" "Items" --limit one                 # each row links one row only; none lifts it
appf db field add "QA/Orders" "Weight" --type rollup --through Items --target Grams --calculate sum
appf db field set "QA/Orders" "Weight" --display ring --display-color grass  # or number, bar; numbers only
appf db field set "QA/Bugs" "Screenshots" --file-names show       # media field: show or hide the file names
```

A formula is checked before it is stored, and the error says what is wrong. `appf db fields` shows the formulas
and the other settings: the date and time format of a date field, the options a rollup counts, whether a media
field shows its file names. `db field type` converts every cell and empties what does not fit: ask the user first, or
make a copy with `db field duplicate`. `db field hide` and `show` change one view only.
A relation is one-way unless you give `--two-way`: then the other database gets a field that links back, and a
link set on either side shows on the other. `db field set ... --one-way --yes` deletes that field with its links:
ask the user first. A relation to its own database needs `--reciprocal-name`.

## Saved filters, sorts and forms

```bash
appf db filter add "QA/Bugs" 'Status is Open'      # also: filter list, filter rm --all
appf db filter add "QA/Bugs" 'Status is New, Confirmed'   # any of several options
appf db sort add "QA/Bugs" 'Found desc'            # also: sort list, sort rm --all
appf db form require "QA/Signup" Name Email        # also: form list, form optional
```

They change the view for everyone who opens it. To look something up, use `db rows --filter`.

Fields belong to the database: a change shows in every view of it.

## Views (the tabs of a database)

```bash
appf db view list "QA/Bugs"                                   # id, layout and name of each tab
appf db view add "QA/Bugs" --layout board --name "By status"  # prints the new view id
appf db view group "QA/Bugs/By status" --by Status --hide "No Status"
appf db view group "QA/Bugs/Grid" --by Found --date-groups month   # a grid, list, gallery or timeline too; --none ungroups
appf db view column move "QA/Bugs/By status" Open --first     # this board only; also --last, --before X, --after X
appf db view column rename "QA/Bugs/By status" Open "To triage"   # rm COLUMN --yes deletes it with its rows
appf db view dates "QA/Bugs/Calendar" --field Found
appf db view layout "QA/Bugs/By status" calendar             # Settings > Layout; adds a "Date" field if none
appf db view calendar "QA/Bugs/Calendar" --week-starts monday --show week
appf db view timeline "QA/Bugs/Timeline" --zoom week --progress Progress
appf db view fields "QA/Bugs/Grid"                            # order, shown, width, wrap, calculation
appf db view calc "QA/Bugs/Grid" Points sum                   # the foot of a grid; none takes it away
appf db field move "QA/Bugs/Grid" Owner --after Title         # also: field width, field wrap
appf db view rm "QA/Bugs/By status" --yes
```

A view is named by its PATH (`QA/Bugs/By status`) or its id, as for `db filter`.

## Delete rows or a field

Run `db row rm` or `db field rm` without `--yes` first. It prints what would go and exits with code
1. Show that to the user and run it again with `--yes` after they agree. Deleting a field loses its
values in every row.

## A new database

`appf page create "QA" "Bugs" --layout grid` prints the page id first (the page the sidebar shows;
use it for `page icon`, `page rename` and the `db` commands), then `view <ID>` (its first tab) and
`database <ID>`. It starts with default fields and three empty rows, first under its parent unless
you give `--after <PAGE>`.
