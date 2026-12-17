# appf-share commands

What other people can see: pages published to the web, pages shared with people, and the members of
the workspace. These are the web app's Share button (its Share and Publish tabs) and Settings > People.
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
access), their role, and `pending` until they accept the invitation. The first line is the general
access, which comes from the space of the page: in a public space, anyone in the workspace has the
access the space gives its members; in a private space access is restricted to the people listed.
Change it in the settings of the space.
Example: `appf page share list General/Notes`

## page share add
`appf page share add <PATH> <EMAIL>... [--access view|comment|edit|full]`
Shares a page with people, or changes the access they have. They can then open it. The server emails
each one; a person who is not in the workspace joins it as a guest who sees only the pages shared with
them. The default access is `view`, as in the web app. The server needs a working mail setup for this.
Example: `appf page share add General/Notes user@example.com --access comment`

## page share rm
`appf page share rm <PATH> <EMAIL>... --yes`
Takes away the access people were given to a page. Without `--yes` it refuses.
Example: `appf page share rm General/Notes user@example.com --yes`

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
