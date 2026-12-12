# Databases

`<DB>` is the PATH of a grid, board or calendar, a view id from `appf db list`, or a database id.
When `appf ls` or `appf tree` gives an id for a new database and `db` answers `permission target was
not found`, use the PATH: that id is the page around the database.

## Look first

```bash
appf db fields "QA/Bugs"                       # names and types
appf --json db rows "QA/Bugs" --limit 20       # [{"id": ..., "cells": {"Field": value}}]
appf --json db row get "QA/Bugs" <ROW_ID>      # every cell and the row's body, in "doc"
```

Read the fields before you write a cell: the name must match exactly, upper and lower case too.

There is no filter for cells. Look at the JSON of one row for the form of each value, then filter:

```bash
appf --json db rows "QA/Bugs" | jq -r '.[] | select(.cells.Status == "Open") | "\(.id)  \(.cells.Title)"'
```

An empty cell can be `""`, `null` or missing, and `test` fails on `null`. For "contains", guard it:
`select((.cells.Title // "") | test("login"; "i"))`. A date cell is an object with `start`, which is
`null` on a cleared date.

## Write rows

| To do this | Run |
|---|---|
| Add a row | `db row add` |
| Change a row you have the id of | `db row set` |
| Write the same row again and again from a script | `db row upsert --key KEY` |

```bash
appf db row add "QA/Bugs" --cell 'Title=Crash on start' --cell 'Tags=ui,startup' --doc-file notes.md
appf db row set "QA/Bugs" <ROW_ID> --cell 'Done=true'
appf db row upsert "QA/Bugs" --key crash-on-start --cell 'Title=Crash on start'
```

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
| date with a time | `2026-12-24T10:00:00+01:00` |
| date range | `{"start":"2026-12-24T10:00:00+01:00","end":"2026-12-24T11:00:00+01:00"}` |
| checklist | `first task,second task`, or `["first task",{"name":"second task","done":true}]` |

- **Date:** write the offset of the user's time zone, and ask for the zone when you do not know it. A
  time without an offset is stored as UTC. A date that does not exist, such as `2026-02-31`, is
  accepted and moves to the next month.
- **`... was created, but these cells are not set`** after `db row add`: the row exists. Run the
  `db row set` command from the message. A second `add` makes a second row.
- **Change a checklist:**
  `db row set ... --cell 'Steps={"check":["first task"],"add":["third task"]}'`, also `uncheck` and
  `remove`. Only `db row set` does this. A plain list replaces every task and clears the ticks.
- **Empty a cell:** `--cell 'Due='`. A checkbox becomes `false`.

An unknown select option is refused and nothing is written. Use one of the names in the error. Add
an option when the user wants a new one: `appf db field option add "QA/Bugs" Status "Blocked"`.

## The body of a row

`--doc TEXT` or `--doc-file F` sets it when the row is made. On a row that exists,
`db row upsert --doc` **replaces the whole body**; without `--doc` the body stays. To change a part
of it, use the `doc` commands with `row:<ROW_ID>`, as on any page:
`appf doc append row:<ROW_ID> --file more.md`. See [write.md](write.md).

## Fields

```bash
appf db field add "QA/Bugs" "Priority" --type select
appf db field option add "QA/Bugs" "Priority" Low High
appf db field rename "QA/Bugs" "Priority" "Urgency"
```

Fields belong to the database: a change shows in every view of it.

## Delete rows or a field

Run `db row rm` or `db field rm` without `--yes` first. It prints what would go and exits with code
1. Show that to the user and run it again with `--yes` after they agree. Deleting a field loses its
values in every row.

## A new database

`appf page create "QA" "Bugs" --layout grid` prints the view id and the database id. It starts with
default fields and three empty rows.
