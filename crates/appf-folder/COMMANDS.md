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
`appf page create <PARENT_PATH> <NAME> [--layout document|grid|board|calendar] [--after <PAGE>]`
Creates a page with the request the web app uses and prints its view id: the page the sidebar shows,
which `page icon`, `page rename` and the `db` commands take. For a grid, board or calendar it then
prints `view <ID>`, the database's first view (the tab inside the page), and `database <ID>`; with
`--json` these are `view_id`, `database_view_id` and `database_id`. The new page goes first under
its parent, whatever its kind, as the web app puts it; with `--after` it goes right after that page,
which must be right under the same parent. `--after` takes the page's name among the parent's pages
(`--after Daily`), its full path or its view id; a name no page under the parent has fails with the
names of the pages there. A database made under a document page is marked embedded,
as the web app marks it; it still shows in the sidebar. The parent cannot be the workspace root.
Example: `appf page create General/Notes "Weekly" --layout grid --after General/Notes/Daily`

## page info
`appf page info <PATH>`
Shows name, id, type, parent, dates, child count, icon, cover, the width of a document and flags,
`favorite` and `locked` among them. The
children are the pages right under it, as `appf tree` and the sidebar show them; with `--json`,
`children` lists them, `icon` holds the icon and `extra.cover` the cover. Pages in the trash do not
count: `appf trash list` shows them.
Example: `appf page info General/Notes`

## page rename
`appf page rename <PATH> <NEW_NAME>`
Renames a page, or a space. The page keeps its icon and cover, as when you change the title in the web app.
Example: `appf page rename General/Notes Journal`

## page move
`appf page move <PATH> <NEW_PARENT_PATH> [--after <VIEW>]`
Moves a page under a new parent. With `--after` it goes right after that page, which must be right under the new parent, otherwise first. `--after` takes the same forms as in `page create`: a name among the new parent's pages, a full path or a view id. To reorder, give the current parent. A page does not go into itself, into a page inside it, or after itself.
Example: `appf page move General/Notes General/Archive --after Old`

## page trash
`appf page trash <PATH>`
Moves the page to the trash. An id that no page has is refused, and so is a page that is in the trash already; for the id of a database, the error names its views.
Example: `appf page trash General/Notes`

## page restore
`appf page restore <VIEW_ID>` or `appf page restore --all`
Takes a page out of the trash. `--all` takes out everything in it, as the trash's Restore All does,
and prints each page.
Example: `appf page restore a0000005-0000-4000-8000-000000000005`

## page delete
`appf page delete <VIEW_ID> --yes`
Deletes one page for good. It must be in the trash already. Without `--yes` it refuses.
Example: `appf page delete a0000005-0000-4000-8000-000000000005 --yes`

## page duplicate
`appf page duplicate <PATH> [--suffix TEXT]`
Copies a page next to the original. The server names the copy "(Copy)" by default; the new id shows in `appf ls`.
Example: `appf page duplicate General/Notes`

## icon names

The web app serves its list of icons at `/af_icons/icons.json`. Before `page icon --icon`,
`space create --icon`, `space icon`, `doc add PAGE callout --icon` and `doc callout-icon --icon` write
anything, `appf` reads that list from the server. A GROUP/NAME that is not in it is refused: the web app
would show an empty gap, or no icon. Capitals count. When the server does not serve the list, for
example a server without the web app, `appf` cannot check the name: it warns on standard error and
writes it as given. Emoji do not need the list.

## page icon
`appf page icon <PATH> <EMOJI | --icon GROUP/NAME [--color COLOUR] | --random [icon] | --file FILE | --url URL | --remove>`
Sets the icon of a page, as the web app's "Add icon" does. The sidebar, the breadcrumb, the page header
and every mention of the page show it. Give one of:
- an emoji, such as `🚀` (the Emoji tab): exactly one, as the picker sets it. A joined emoji, a flag,
  a keycap or an emoji with a skin tone counts as one; two emoji or letters are refused;
- `--icon GROUP/NAME`, an icon of the Icon tab, such as `artificial_intelligence/ai-chip-spark`, with
  `--color`: purple (the default), rose, cyan, yellow, pink, green, lime, indigo, gray, red, blue or
  orange, the twelve colours of the web app in its order. A name that the web app's list of icons does
  not have is refused, and nothing is written, see [icon names](#icon-names);
- `--random`, a random emoji, as the Shuffle button of the Emoji tab does; `appf` picks among the faces,
  animals, plants and food. `--random icon` picks a random icon of the server's list in a random colour,
  as the Shuffle button of the Icon tab does;
- `--file`, an image that is uploaded to the files of the page (the Upload tab);
- `--url`, an image on the web, shown the same way;
- `--remove`, which leaves the page without an icon.

Examples: `appf page icon General/Notes 🚀`,
`appf page icon General/Notes --icon artificial_intelligence/ai-chip-spark --color green`,
`appf page icon General/Notes --file logo.png`, `appf page icon General/Notes --random icon`

## page cover
`appf page cover <PATH> <COLOUR | --file FILE | --url URL | --remove>`
Sets the cover, the wide picture above the title. The colours are those of the web app's Colors tab, in
its order: purple, pink, light-pink, orange, yellow, lime, green, aqua, blue, gray (also `tint1` to
`tint10`), and its second row, `gradient1` to `gradient10`. `--file` uploads an image to the files of the
page, `--url` shows an image on the web (the Upload and Embed link tabs). The web app's Unsplash tab
needs an Unsplash key; `appf` has no such choice. The cover is kept with the other settings of the page,
and `appf` changes only the cover.
Examples: `appf page cover General/Notes blue`, `appf page cover General/Notes gradient3`,
`appf page cover General/Notes --remove`

## page favorite / unfavorite
`appf page favorite <PATH> [--unpinned]`, `appf page unfavorite <PATH>`
Adds a page to the Favorites of the sidebar, or takes it out, as the star at the top right of a page
does. The web app always pins a favorite, which shows it in the Favorites list. With `--unpinned` the
page is a favorite that the web app lists only under More.
Example: `appf page favorite General/Notes`

## page favorites
`appf page favorites`
Lists the favorites in the order the web app shows them: the pinned ones first, then the others, each
newest first. `SHOWN IN` says `sidebar` or `more`. Read only.
Example: `appf page favorites`

## page recent
`appf page recent`
Lists the recent pages that the Search window of the web app shows, the last one opened first. The web
app adds a page there each time you open it. `appf` reads pages without adding them, so that a script
that reads many pages does not fill the list. Read only.
Example: `appf page recent`

## page lock / unlock
`appf page lock <PATH>`, `appf page unlock <PATH>`
Locks a document page, as the web app's Lock page does, or unlocks it. The web app then shows the page
read-only with a "Locked" badge. While a page is locked, the `doc` commands that change its text refuse
it and say so, to members and to guests the page is shared with; comments can still be added, as in the
web app. The page keeps its name, icon and cover.
Only a document page can be locked.
Example: `appf page lock General/Notes`

## page width
`appf page width <PATH> <default|full|PX>`
Sets how wide the text of a document page is, as the web app's Document width: `default` (952 px),
`full` (the whole window), or a width in pixels from 480 to 1920 (Custom width). The other settings of
the page, such as the cover, stay. A locked page is refused, as the web app greys the item out.
`page info` shows the width.
Example: `appf page width General/Notes 1200`

## page history
`appf page history <PATH> [--show VERSION]`
Lists the saved versions of a document page, newest first, as the web app's Version history: id, time
and name. `--show` prints one version as Markdown, as `doc get` prints the page. The server saves a
version when a page is restored (the text it had); AppFlowy Cloud 0.22.6 saves none on its own, and
the web app does not ask for one, so a new page has no versions.
Example: `appf page history General/Notes --show 0a1b2c3d-0000-4000-8000-000000000001`

## page restore-version
`appf page restore-version <PATH> <VERSION>`
Brings a document page back to a saved version, as the web app's Restore button. The text the page had
is kept as a new version, so a restore can be undone with another restore. The web app shows the page
as restored, also where it is open.
Example: `appf page restore-version General/Notes 0a1b2c3d-0000-4000-8000-000000000001`

## trash list
`appf trash list`
Shows what is in the trash. Read only. There is no command to empty the trash.
Example: `appf trash list`

## space list
`appf space list`
Shows the spaces of the workspace: view id, access, icon with its colour, and name. Read only.
Example: `appf space list`

## space create
`appf space create <NAME> [--icon GROUP/NAME [--color COLOUR]] [--private | --custom] [--members LEVEL] [--others LEVEL] [--yes]`
Creates a space, as Create new space in the New page window does, and prints its view id. It is Public
(everyone in the workspace can open it) unless `--private` (only you can) or `--custom`, with the levels
of `space access`. The icon and colours are those of `space icon`; without an icon the web app shows the
first letter of the name. The web app also puts an empty page in a new space; `appf` leaves it empty.
Example: `appf space create Marketing --icon map_travel/airplane --color orange`

## space rename
`appf space rename <SPACE> <NEW_NAME>`
Gives a space a new name, as Manage Space does. Its pages, icon and access stay. A page is refused.
Example: `appf space rename Marketing "Sales and marketing"`

## space duplicate
`appf space duplicate <SPACE>`
Copies a space with every page in it, as Duplicate Space does, and prints the id of the copy. The copy is
named "NAME (Copy)" and keeps the icon, the colour and the access.
Example: `appf space duplicate Marketing`

## space delete
`appf space delete <SPACE> --yes`
Does what the web app's Delete does: the space and every page in it go to the trash. Nothing is deleted
for good: `appf page restore <VIEW_ID>` brings the space back with its pages, and `appf page delete
<VIEW_ID> --yes` deletes it for good from the trash. Without `--yes` it refuses.
Example: `appf space delete Marketing --yes`

## space access
`appf space access <SPACE> <public|custom|private> [--members LEVEL] [--others LEVEL] [--yes]`
Sets the Space access of Manage Space: `public` (everyone in the workspace can open it), `custom` (the
members and groups of the space get one level, everyone else in the workspace another) or `private` (only
you can). The levels are those of its menus: `full`, `edit`, `comment` (Can view and comment), `view`, and
`none` (No access) for `--others`. A public space offers `full`, `edit` or `view` to its members. A space
made custom keeps its members' level and lets everyone else view, as the web app does; `space group add`
then gives it groups. The other settings of the space stay. Making a space private takes it away from the
other members, and full access lets people manage the space, so both need `--yes`, as the web app asks.
`space list` shows the access.
Examples: `appf space access Marketing custom --others none`, `appf space access Marketing private --yes`

## space icon, space color
`appf space icon <SPACE> <GROUP/NAME [--color COLOUR] | --remove>`, `appf space color <SPACE> <COLOUR>`
Set the icon of a space and the colour behind it, as the icon in its Manage Space window does. The icon is
one of the Icon tab, named as for `page icon --icon`, such as `map_travel/airplane`; the colours are the same
twelve. Without `--color` the space keeps its colour. `--remove` takes away both: the web app then shows the
first letter of the name. To rename a space, use `appf space rename`.
Examples: `appf space icon General map_travel/airplane --color orange`, `appf space color General blue`
