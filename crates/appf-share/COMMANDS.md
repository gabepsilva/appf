# appf-share commands

What other people can see: pages published to the web, pages shared with people and groups, the members
and groups of the workspace, and access requests. These are the web app's Share button (its Share and
Publish tabs) and Settings > People.
The notifications that tell you what others did are here too: the bell's inbox.
A PATH is `Space/Page/Sub` or a view id. Add `--json` for raw JSON.

## page publish
`appf page publish <PATH> [--name NAME] [--comments on|off] [--duplicate on|off]`
Publishes a page to the web, as the Publish tab does, and prints its public address. Anyone who has the
address can read the page without signing in. The address is the web app's address, the publish
namespace of the workspace and `NAME`; the server picks a name when `--name` is left out. `--comments`
lets visitors comment, `--duplicate` lets them copy the page into their own workspace ("Duplicate as
template"); both are on by default. The public page is a copy: run `page publish` again to update it
with the page as it is now. Then `--name`, `--comments` and `--duplicate` change only what you give.
Example: `appf page publish General/Notes --name notes --comments off`

## page unpublish
`appf page unpublish <PATH> --yes`
Takes a page off the web: its public address stops working. Without `--yes` it refuses.
Example: `appf page unpublish General/Notes --yes`

## page published
`appf page published [PATH]`
Without PATH, lists every published page of the workspace, newest first, with its public address.
With PATH, shows how that page is published: address, name, comments, duplicate, when and by whom.
Example: `appf page published`

## site
`appf site`, `appf site namespace <NAMESPACE>`, `appf site homepage <PATH> | --remove`
The Sites window of the web app, which the Publish tab opens: the namespace of the workspace and its homepage.
The namespace is the part of every public address after the server's address; the server makes one for each
workspace and may refuse a namespace that is taken or holds signs it does not accept. The first namespace, the workspace
id, cannot be had back once it changed: the server says it is taken. The homepage is the
published page that the address of the namespace opens. Only a published page can be the homepage.
Only the owner of the workspace can change them.
Example: `appf site namespace team-docs`, then `appf site homepage General/Notes`

## page share list
`appf page share list <PATH>`
Shows who can open a page: each person with their access (can view, can comment, can edit, full
access), their role, and `pending` until they accept the invitation; then the groups the page is
shared with, with their access and number of members. The first line is the general
access, which comes from the space of the page: in a public space, anyone in the workspace has the
access the space gives its members; in a private space access is restricted to the people listed.
Change it with `appf space access`.
Example: `appf page share list General/Notes`

## page share add
`appf page share add <PATH> [EMAIL]... [--group GROUP]... [--access view|comment|edit|full]`
Shares a page with people or groups, or changes the access they have, as the "Email or group" box of
the Share tab does. They can then open it. The server emails each person; a person who is not in the
workspace joins it as a guest who sees only the pages shared with them. A group is named by its name or
id (`groups list`); the server sends no email for it. The default access is `view`, as in the web app.
The server needs a working mail setup for people.

A guest runs `appf` with `-w WORKSPACE_ID` and names a shared page by its id or its path: `ls` and
`tree` show the pages shared with them. With `edit` they change its text, upload files to it, create
pages under it, and change the rows and fields of a shared database; they add, rename and lay out its
views, but the server lets them neither move nor remove one. With `view` or `comment`, `page create` and
the `doc` commands that change the text refuse the page. The server refuses `page publish` to every
guest, and `page trash` and `page share add` to a guest below `full`.
Example: `appf page share add General/Notes user@example.com --group Team --access comment`

## page share rm
`appf page share rm <PATH> [EMAIL]... [--group GROUP]... --yes`
Takes away the access people or groups were given to a page. Without `--yes` it refuses.
Example: `appf page share rm General/Notes --group Team --yes`

## page share link
`appf page share link <PATH>`
Prints the link to the page in the web app ("Copy link"). Only people with access can open it.
Example: `appf page share link General/Notes`

## members list
`appf members list`
Lists the members of the workspace with their role (Owner, Member, Guest) and the day they joined, or
`pending` for an invitation not yet accepted.

## members invite
`appf members invite <EMAIL>...`
Invites people to the workspace as members, as Settings > People does. The server emails each one an
invitation. A self-hosted server without a license has one seat, and refuses with "Seat limit
reached".
Example: `appf members invite user@example.com`

## members role
`appf members role <EMAIL> member|guest`
Changes the role of someone in the workspace. The web app offers "Turn into member" for a guest in the
Share tab. Making a guest a member takes a seat.
Example: `appf members role user@example.com member`

## members rm
`appf members rm <EMAIL>... --yes`
Removes people from the workspace; they lose access to all its pages. Without `--yes` it refuses.
Example: `appf members rm user@example.com --yes`

## members link
`appf members link [--new]`
Prints the invite link of the workspace ("Copy link"), and makes one when there is none. Anyone who has
the link can join the workspace. `--new` makes a new link ("generate a new link"); the old one stops working.
Example: `appf members link`

## groups
`appf groups list`, `groups create <NAME>`, `groups rename <GROUP> <NAME>`, `groups delete <GROUP> --yes`,
`groups members <GROUP>`, `groups add <GROUP> <EMAIL>...`, `groups rm <GROUP> <EMAIL>...`
The groups of Settings > People > Groups. A group gathers members of the workspace, so that a page or a
space can be shared with all of them at once. GROUP is the name of a group, in any case, or its id.
Two groups cannot have the same name. Only members can be in a group: the server refuses a guest. Deleting
a group takes away the access it gave; without `--yes` it refuses. Only the owner of the workspace can
change groups.
Example: `appf groups create Team`, then `appf groups add Team user@example.com`

## space group
`appf space group list <SPACE>`, `space group add <SPACE> <GROUP> [--role member|owner] [--yes]`,
`space group rm <SPACE> <GROUP> --yes`
The groups in the Members tab of Manage Space. Only a space with Custom access has one: make it Custom with
`appf space access SPACE custom` first; `appf` refuses on a public or private space. A `member` group gets the
access the space gives its members; an `owner` group gets full access and can manage the space, so it
needs `--yes`, as the web app asks "Make this group Space owners?". `add` on a group already there
changes its role. `rm` takes the group off the space; without `--yes` it refuses.
Example: `appf space group add Marketing Team`

## access
`appf access request <LINK|VIEW_ID>`, `appf access list`, `appf access approve <LINK|REQUEST_ID>`
Access requests, as the web app's "Request access" button and its approve page. Someone who opens the link
of a page they cannot see asks the owner of the workspace for access with `request`, giving that link, or
a view id of the workspace that `-w` names. The server emails the owner with an Approve link and puts the
request in the owner's inbox. `list` shows those requests: who asked for which page. The request id is
only in the email: `approve` takes its Approve link, or the id, and the person can then view the page. The
web app has no Decline button, and neither has `appf`; to give more than view, use `page share add`. A
request already approved is refused. A second request for the same page is refused while the first waits.
Example: `appf access approve "https://appflowy.example.com/app/approve-request?request_id=ID"`

## inbox
`appf inbox [--unread | --archived] [--limit N]`, `appf inbox read <ID>... | --all`,
`appf inbox archive <ID>... | --all`
The notifications of the bell, newest first: the Inbox tab, or the Unread or Archived tab. `*` marks
one not read yet. A notification says who did what on which page: a mention of you, a reply or comment,
a page shared with you or a change of your access, an invitation, a reminder. The server makes them for
the person they are for: mentioning yourself makes none. `read` marks notifications as read; `archive`
moves them to the Archived tab. `--all` acts on the whole Inbox (Mark all as read, Archive all). An id
that is not in your inbox or archive is refused, and nothing is changed.
Example: `appf inbox read --all`
