# appf-folder commands

A PATH is `Space/Page/Sub` (names match without case) or a view id. Add `--json` for raw JSON.

## ls
`appf ls [PATH]`
Lists the direct children, one per line: type, view id, name. No PATH means the workspace root.
Example: `appf ls General`

## tree
`appf tree [PATH] [--depth N]`
Shows the subtree, indented. `--depth` limits the levels below the start.
Example: `appf tree General --depth 2`

## search
`appf search <QUERY> [--limit N]`
Full-text search. Prints the view id and a preview for each hit. The limit is 10 by default.
Example: `appf search "release notes" --limit 5`

## page create
`appf page create <PARENT_PATH> <NAME> [--layout document|grid|board|calendar]`
Creates a page and prints its view id, and the database id when there is one. The parent cannot be the workspace root.
Example: `appf page create General/Notes "Weekly" --layout grid`

## page info
`appf page info <PATH>`
Shows name, id, type, parent, dates, child count and flags. The children are the pages right under it,
as `appf tree` and the sidebar show them; with `--json`, `children` lists them.
Example: `appf page info General/Notes`

## page rename
`appf page rename <PATH> <NEW_NAME>`
Example: `appf page rename General/Notes Journal`

## page move
`appf page move <PATH> <NEW_PARENT_PATH> [--after <VIEW>]`
Moves a page under a new parent. With `--after` it goes right after that sibling, otherwise first. To reorder, give the current parent.
Example: `appf page move General/Notes General/Archive --after General/Archive/Old`

## page trash
`appf page trash <PATH>`
Moves the page to the trash.
Example: `appf page trash General/Notes`

## page restore
`appf page restore <VIEW_ID>`
Takes a page out of the trash.
Example: `appf page restore a0000005-0000-4000-8000-000000000005`

## page delete
`appf page delete <VIEW_ID> --yes`
Deletes one page for good. It must be in the trash already. Without `--yes` it refuses.
Example: `appf page delete a0000005-0000-4000-8000-000000000005 --yes`

## page duplicate
`appf page duplicate <PATH> [--suffix TEXT]`
Copies a page next to the original. The server names the copy "(Copy)" by default; the new id shows in `appf ls`.
Example: `appf page duplicate General/Notes`

## trash list
`appf trash list`
Shows what is in the trash. Read only. There is no command to empty the trash.
Example: `appf trash list`

## space list
`appf space list`
Shows the spaces of the workspace. Read only.
Example: `appf space list`
