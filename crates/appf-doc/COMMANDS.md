# Document commands

PATH is `Space/Page/Sub` (names match without case) or an id. A bare id is
used as the document id with no folder lookup, so a database row's document
works too. Add `--json` before the command name for JSON output.

## doc get

Print a document. Markdown by default; `--format json` prints the server's
JSON form of the document (blocks, children map, text map).
Every block with content is shown: one with no Markdown form is an HTML comment that names it, for example
`<!-- outline: table of contents of this page -->`. A line break inside a block is written as `<br>`.
Mentions and inline formulas are printed in the form that writes them, so the text can go back
through `doc set-text` or `doc append` unchanged: see [Mentions, dates and formulas inside a
line](#mentions-dates-and-formulas-inside-a-line).
In Markdown, a page mention, sub-page or database block shows the name from the folder tree, which is fetched only when the document names other views; an id the tree does not list, or a folder request that fails or takes longer than 5 seconds, leaves the stored or generic label.

    appf doc get <PATH> [--format markdown|json]

    appf doc get "General/Notes/Meeting"

## Mentions, dates and formulas inside a line

The web app puts a mention (`@`), a date, a reminder or an inline equation anywhere in a line. In
the text of `doc append`, `save`, `doc add` and `doc set-text` they are written like this, and
`doc get` prints them the same way:

| Write | What the line holds |
| --- | --- |
| `@[Plan](General/Plan)` or `@[Plan](VIEW_ID)` | A mention of a page. `VIEW_ID#BLOCK_ID` points at one block of it. |
| `@[Plan](subpage:General/Plan)` or `@[Plan](subpage:VIEW_ID)` | A sub-page mention, as "Create sub-page" of the web app's `@` menu puts it in a line. It points at a page that exists: make the page first with `page create`. |
| `@[Example](https://example.com)` | A mention of a web address (the web app: paste it, choose Mention). |
| `@[Ada](person:ada@example.com)` | A mention of a member of the workspace, by email, name or id. |
| `@[24 Dec](date:2026-12-24)` | A date. `date:2026-12-24T09:00` shows the time too; `date:START/END` is a range. |
| `@[Call](date:2026-12-24T09:00?reminder=oneHourBefore)` | A date with a reminder. |
| `$E=mc^2$` | An inline formula. |

- The text in `[ ]` is only a label for the reader: the app shows the page's current name, the date
  in the reader's format, and the member's name. `doc get` writes the page name, the date and the
  member's name there.
- The reminders are those of the web app's date picker: `atTimeOfEvent`, `fiveMinsBefore`,
  `tenMinsBefore`, `fifteenMinsBefore`, `thirtyMinsBefore`, `oneHourBefore`, `twoHoursBefore`,
  `onDayOfEvent`, `oneDayBefore`, `twoDaysBefore`, `oneWeekBefore`, and `none`. A reminder is stored
  in the mention, with an id and the option, as the web app stores it; the server reads it from the
  document. To remove one, write the date without `?reminder=` (or with `?reminder=none`) in
  `doc set-text`: the reminder keeps its id and is set to `none`, as the web app's "None" does.
- A day that does not exist, such as `date:2025-02-30`, is refused.
- A time without a zone (`date:2026-12-24T09:00`) is the time of this computer's time zone on that
  day: it is stored with that offset (`2026-12-24T09:00:00.000-05:00`), as the web app's `@` menu
  does, so readers in other time zones see the same moment. A time with `Z` or an offset
  (`-05:00`) is kept as written. A date without a time has no zone: every reader sees that day.
- A mention of a member is stored with the member's id and name, the page and the block, as the web
  app stores it. When the member is someone else, `appf` tells the server, as the web app does, so the
  member sees the mention; `--notify` also sends a notification, as the web app's switch "Send
  notification" does. Mentioning yourself tells nobody. When telling the server fails after the text
  is written, the command still succeeds: a warning on standard error (and `warning` in `--json`)
  says so. Do not run the command again then: the text is in the document already.
- A formula starts with `$` that is followed by a character other than a space, and ends at the next
  `$` that follows a character other than a space and is not followed by a digit. So "It costs $5 and
  $10" stays text. Write `\$` and `\@` for the signs themselves; `doc get` writes them so where they
  would otherwise start a formula or a mention.
- A date that is not a date, an unknown reminder, a reminder from `atTimeOfEvent` to
  `twoHoursBefore` on a date without a time (the web app offers those only with a time), a member
  that is not in the workspace and a page that is not there are refused before anything is
  written. A page given by its path must be in the folder tree; a page given by its id is looked up
  in the folder tree, and an id the tree does not list (it is 10 levels deep) is asked of the server,
  once per command. An id the server does not know is refused; when the server cannot be asked, the
  id is kept. The `#BLOCK_ID` part is not checked. This holds for every text: also the `--text` of `doc add columns` and the cells of
  `doc add table`. `import` keeps such a mention as plain text instead, with a warning.

## doc blocks

List the top-level blocks in order: index, block id, type, and a short text
preview. Use it to find a block id or a place for `--index`. It warns when a
child list names a block that does not exist.

    appf doc blocks <PATH>

    appf doc blocks "General/Notes/Meeting"

`--all` lists every block, also the ones inside other blocks (a list item under a list item, a
line under a toggle). Each row shows the block's place among its siblings, its id, indented by
depth, its type, and the id of the block it is inside. Use it to find the id for `doc set-text`
and `doc move-block`.

    appf doc blocks <PATH> --all

    appf doc blocks "General/Notes/Meeting" --all

With `--json`, a block that has text also has `text`: the pieces of its text in order, with their
marks. This is the read that shows the colour of text, which Markdown cannot hold; `doc get` and
`doc get --format json` give the text without it.

    appf --json doc blocks "General/Notes/Meeting" --all

    {"index": 0, "depth": 0, "id": "7eecf53097", "type": "paragraph", "parent": "...", "preview": "An urgent note",
     "text": [
       {"insert": "An "},
       {"insert": "urgent", "attributes": {"bold": true, "font_color": "#cc4e4e", "af_text_color": "text-color-1"},
        "text_color": "rose"},
       {"insert": " note"}]}

- `insert` is the characters of the piece. `attributes` is its marks as the document stores them:
  `bold`, `italic`, `underline`, `strikethrough`, `code`, `href` (a link), `mention`, `formula`,
  the colour keys `font_color`, `af_text_color`, `bg_color` and `af_background_color` (see
  [Colours](#colours)), `font_family` (see [doc font](#doc-font)), and any other key an app wrote. A piece without marks has no `attributes`.
- `text_color` and `text_background` are the colour in the form that `doc text-color` and
  `doc text-background` take: a name such as `rose`, or `#RRGGBB` (`#RRGGBBAA` when the opacity is
  not the one those commands give). So `appf doc text-color <PATH> <BLOCK_ID> <text_color> --match
  <insert>` writes the same colour on a copy. A colour in a form those commands cannot write (one
  that another app stored as `rgb(...)` or `#RRGGBB`) has no such key: read it in `attributes`.
- A block without text (an image, a divider) has no `text`. The table for people does not change.

## doc append

Add Markdown at the end of a document. The text comes from `--file`,
TEXT, or standard input when TEXT is left out or is `-`.

    appf doc append <PATH> [TEXT | --file F] [--replace-blank] [--smart-symbols] [--notify]

    appf doc append "General/Notes/Meeting" "- one more point"
    echo "- one more point" | appf doc append "General/Notes/Meeting"
    appf doc append "General/Notes/Meeting" 'See @[Plan](General/Plan) by @[24 Dec](date:2026-12-24)'
    appf doc append "General/Notes/Meeting" --file page.md --replace-blank

- A new page and a new row body start with one empty paragraph. When the document holds nothing but
  that paragraph, the text takes its place. `--json` then also prints `replaced_empty_paragraph`,
  the id of the removed block. The paragraph is removed after the text is in, and only if it is
  still empty and still first. `appf` knows it by its id, which the server makes from the id of the
  page, so an empty line that somebody added stays (see [doc add](#doc-add)).
- When the page holds nothing but other blank lines, they stay and the text goes below them. A note
  on standard error (`note` with `--json`) gives the `doc rm-block` command that removes them.
  `--replace-blank` puts the text in their place, however many there are; `--json` then prints their
  ids in `replaced_blank_lines`. A page that holds anything else keeps its blank lines, with the
  option too.
- When the document cannot be read, or the empty paragraphs cannot be removed, the text is added all the
  same and the command succeeds. A note on standard error says that they may still be there; `--json` also has it as `note`. Do not run the command again: that adds the text twice.
  Use `doc rm-block` for them.
- It prints the id of the page. For a row it prints the row and the id of its document:
  `Added 1 block(s) to row:ROW_ID (document DOC_ID)`.
- A paragraph with a style of its own (an alignment, a colour, an indent) is not taken as empty.
- Text that somebody types into the empty paragraph at the very moment it is removed is lost.
- The blocks are sent one by one. When one is refused, the command fails and says how many are in
  the document. Do not run the same command again: append only the rest.
- Blocks inside a block (the items under a list item, the rows of a table) are stored in the order
  of the Markdown, as `save` stores them. The server's append call puts a block that comes after a
  sibling with blocks of its own in front of that sibling, and no order sent to it keeps such a
  block in place. When the text holds one, `doc append` reads the document and writes every block
  of the text as an edit of the document, the way `doc add` writes a block, one block at a time.
  The document must then be readable.
- A byte order mark at the start of a file or of standard input is dropped. This holds for `save`,
  `doc add` and `doc set-text` too.
- A numbered list keeps its first number: `5. Item` starts the list at 5. Each item stores its
  number, the first one plus its place in the list, as the web app does with pasted Markdown. This
  holds for `save` and `import` too.
- `- `, `* ` and `+ ` start a bulleted list item, as in the web app. `*italic*` and `_italic_` are
  italic, `**bold**` and `__bold__` are bold. An underscore inside a word (`snake_case`) stays text;
  `<u>underline</u>` is underlined, `~~strikethrough~~` is struck through, `` `code` `` is code and
  `[a link](https://example.com)` is a link, as `doc get` prints them; other spellings of underline
  (`++text++`, `<ins>`) stay text. The address of a link or an image may hold pairs of parentheses:
  `[F](https://example.com/F_(m))`. Write an address with a single one, or with spaces, between `<`
  and `>`. `\_` keeps an underscore as text anywhere. `doc get` writes `\_` for an underscore that could
  read as a mark, and `\+` for a paragraph that starts with `+ `. This holds for `save`, `import`,
  `doc add` and `doc set-text` too.
- Lines with no blank line between them are one paragraph, with a line break where the line ends,
  as the web app reads pasted Markdown. A `\` at the end of a line is that line break too. Consecutive `> ` lines are one quote; a bare `>` line splits
  two quotes. A heading, a list item, a to-do, a quote, a divider, a table, a formula, an image or a
  code fence on the next line starts a block of its own. A line under a list item stays a block
  inside that item. `doc get` writes a line break inside a block as `<br>`, and `<br>` reads back as
  a line break.
- Only spaces and tabs count as blank. A line that holds only a no-break space (U+00A0) is a
  paragraph, and a heading, a list item, a to-do or a quote keeps the spaces and no-break spaces at
  its end, as a paragraph does. A heading's `#` and a numbered item's `1.` must be followed by a space
  or a tab; `-`, `*`, `+`, `- [ ]` and `>` by a space. A no-break space does not count. Only that
  one space or tab ends the marker: more spaces or tabs after it are the start of the text, so
  `##  Title` is the heading ` Title` and `1.  Item` the item ` Item`. `doc get` writes them so, and
  they read back the same.
- A code block stands between two lines of three or more backticks, or of three or more tildes
  (`~~~`), with the language after the first: "```js" or "~~~js". It ends at a line of the same sign.
- A line of only `&nbsp;` is one empty paragraph. `doc get` writes an empty paragraph so, at the top
  level and under a list item, so `doc get` and then `doc append` or `save` keep the empty lines. The
  web app's Markdown paste reads `&nbsp;` as a line that looks empty (it holds a no-break space). A
  page that holds only one empty paragraph prints as an empty page; an empty paragraph in a
  table cell, a quote, a callout or a column of nothing else prints nothing. `doc get` writes
  `\&nbsp;` for a paragraph whose text is `&nbsp;`, and `\&` reads back as `&`.
- In a table cell, `<br>` splits the cell into lines. A line that starts with `- [ ]` or `- [x]` is
  a to-do in the cell, also with no text after it. A line that starts with `- `, `* ` or `+ `, or
  with digits, a dot and a space or a tab (`1. `), and has text after that, is a bulleted or a
  numbered item, as `doc get` writes them. A line that is only a marker, such as `-`, `*` or `1.`,
  stays text; the other lines are one paragraph. `\- ` keeps the dash as text, and a
  `<br>` inside inline code, a formula or a link stays text. `doc get` writes `\-`, `\+` and `1\.`
  for a paragraph line in a cell or block that starts like a list item. This holds for `doc add table`
  too. A block inside a list item in a cell cannot be written and is counted by `export` as "block
  inside a table cell".
- An image `![alt](URL)` keeps its alt text as its caption. `![](URL)` stores no caption, as a new
  image of the web app, so the web app shows no "Write a caption..." under it.
- `--smart-symbols` turns `->` into →, `=>` into ⇒ and `--` into —, as the web app does while you
  type. Without it the text stays as written, as when you paste it into the web app. The text is
  read from left to right as it would be typed: `---` becomes `—-` and `-->` becomes `—>`. A code
  block, inline code, a formula, a mention, the address of a link and a web address in the text
  (`https://...`, `www....`, `mailto:...`) stay as written; the text of a link is changed.

## save

Make a new page under PARENT_PATH with Markdown as its content, and print the
new page's view id.

    appf save <PARENT_PATH> <TITLE> [--file F | --content TEXT] [--smart-symbols] [--notify]

    appf save "General/Notes" "Summary" --file summary.md

With `--json`, `view_id` is the id of the new page, as in `page create`. `page.view_id` holds the same id.

`--smart-symbols` and `--notify` work as in `doc append`. The new page gets its view id from
`appf`, so a mention of a member in it is stored with that page and the server is told, as in
`doc append`.

## doc video

Put a video block into a document. `--url` links a video on the web.
`--file` uploads a local file into the document's file storage first.
`--index` sets the top-level position (0 is the top); the default is the end.

    appf doc video <PATH> (--url URL | --file LOCAL) [--name NAME] [--index N] [--keep-empty-start]

    appf doc video "General/Notes/Meeting" --file demo.mp4 --name "Demo"

## doc image

Put an image block into a document, from a link or an uploaded file.

    appf doc image <PATH> (--url URL | --file LOCAL) [--index N] [--width PIXELS] [--keep-empty-start]

    appf doc image "General/Notes/Meeting" --url https://example.com/chart.png --index 0

    appf doc image "General/Notes/Meeting" --file logo.png --width 320

The image is centred. It fills the width of the text, as in the web app, until it is resized in the
app. `--width` sets its width in pixels, a number above 0; the height follows. A width with
decimals, such as `347.6484375`, is kept as given, as the web app keeps the width left by dragging the
image's edge; a whole width is stored as a whole number. `doc align` puts the image left or right.
`doc image-width` changes the width of an image that is on the page already: see
[Block actions](#block-actions).
`--keep-empty-start` is described under [doc add](#doc-add), which also makes an image block without
a file.

## doc rm-block

Remove blocks by id. Each block leaves its parent's child list, and the block,
everything inside it, and their texts are deleted. If one id is unknown,
nothing is changed.

    appf doc rm-block <PATH> <BLOCK_ID>...

    appf doc rm-block "General/Notes/Meeting" 7eecf53097 MjMt60s-4r

An option such as `-w` or `--json` may stand after the ids.

## doc set-text

Change the text of one block. TEXT replaces the whole text of the block. It is one line; Markdown
marks such as `**bold**`, `*italic*`, `<u>underline</u>`, `~~strikethrough~~`, `` `code` `` and
`[a link](https://...)` work. The block keeps
its id, its kind, its data (the level of a heading, the tick of a to-do) and the blocks inside it.
Leave TEXT out, or give `-`, to read it from standard input.

    appf doc set-text <PATH> <BLOCK_ID> [TEXT] [--checked true|false] [--replace-all] [--notify]

    appf doc set-text "General/Notes/Meeting" 7eecf53097 "The **new** plan, see [the site](https://example.com)"
    appf doc set-text "General/Notes/Meeting" MjMt60s-4r "Send the minutes" --checked true
    appf doc set-text "General/Notes/Meeting" MjMt60s-4r --checked false
    echo "Text from a script" | appf doc set-text row:a0000008-0000-4000-8000-000000000008 7eecf53097
    appf doc set-text "General/Notes/Meeting" 7eecf53097 'See @[Plan](General/Plan) for $a^2$'

- `--checked true|false` ticks or clears a to-do block. With `--checked` and no TEXT, only the tick
  changes, and standard input is not read.
- A code block takes text of several lines and keeps it as it is, without Markdown.
- Mentions and formulas are written as `doc get` prints them (see above). A new text that holds
  fewer of them than the block holds is refused, so that none is lost by mistake; so is any text for
  a block that holds one that set-text cannot write, such as a mention of a database row.
  `--replace-all` writes the text all the same and drops them.
- A block whose text has comments on it (`doc comment`) is refused too: a new text takes the marks
  of the comments off, and the comments then belong to no text and no longer show in the Comments
  panel. `--replace-all` writes the text all the same; delete such comments with
  `doc comment delete`. `--checked` alone changes
  only the tick, so it is never refused for this.
- A block that has no text (an image, a divider, a table, the page itself) is refused, and so is
  text of several lines for a block that is not a code block. Nothing is changed then.

## doc move-block

Move one block to another place in the same document. The blocks inside it move with it. Give
exactly one place:

| Option | Where the block goes |
|---|---|
| `--before <BLOCK_ID>` | Right before that block, inside the same parent as that block. |
| `--after <BLOCK_ID>` | Right after that block, inside the same parent as that block. |
| `--into <BLOCK_ID>` | Inside that block, as its last child. |
| `--top` | First on the page. |
| `--bottom` | Last on the page. |

    appf doc move-block <PATH> <BLOCK_ID> (--before ID | --after ID | --into ID | --top | --bottom)

    appf doc move-block "General/Notes/Meeting" 7eecf53097 --top
    appf doc move-block "General/Notes/Meeting" MjMt60s-4r --into 0yYzpCzwQP
    appf --json doc move-block "General/Notes/Meeting" 7eecf53097 --after MjMt60s-4r

- The moved block and the blocks inside it keep their ids, so `doc link`, a block mention
  `@[text](PAGE#BLOCK_ID)`, a comment on the block and a script that holds the id still find it. The
  web app does not: when you drag a block or press Tab, it gives the block and the blocks inside it
  new ids. With `--json`, `block_id` is the id of the block, and `ids` maps each moved id to itself.
- The move is sent as two changes, one right after the other: the first takes the block and the
  blocks inside it out, the second puts them back at the new place, with the same ids, text,
  marks, comments and children. So the id is never in two places at once, and a web app that has
  the page open redraws the block at its new place; the web app redraws only blocks that are added
  or removed. If the server refuses the second change, the command says so and prints the missing
  blocks; their text stays in the page.
- If appf is stopped or loses the server between the two changes, the block is missing from the
  page until it is put back. When appf can still answer, it prints the missing blocks as JSON (id,
  type, parent, settings and the keys of their children and text) to add back by hand. A change to
  a block's settings (not its text) made in the web app during the move can be lost.
- When the same block is moved by two people at the same moment, the command checks the page
  after its move and takes the block out of every list but the one of its parent.
- Refused, with nothing changed: the page itself; a move of a block into itself or into a block
  inside it; a target that cannot hold blocks (a heading, an image, a code block); a row or a cell
  of a table and a column, which do not move on their own; the only block of a column.
- When the block is already at that place, the command says so and sends nothing.

## doc comment

Comments on the text of a page, as the web app's "Add a comment" and its Comments panel. A comment
goes on a piece of text in one block: the text is marked with the comment's id, and the comment and
its replies are kept on the server.

    appf doc comment list <PATH> [--show open|resolved|all]
    appf doc comment add <PATH> <BLOCK_ID> <TEXT> [--on WORDS [--nth N]]
    appf doc comment reply <PATH> <COMMENT_ID> <TEXT>
    appf doc comment resolve <PATH> <COMMENT_ID> [--reopen]
    appf doc comment delete <PATH> <COMMENT_ID>

    appf doc comment add "General/Notes/Meeting" MjMt60s-4r "Which date?" --on "next week"
    appf doc comment add "General/Notes/Meeting" MjMt60s-4r "Check the whole line"
    appf doc comment list "General/Notes/Meeting"
    appf doc comment reply "General/Notes/Meeting" 0f9e5c1a-... "The 12th."
    appf doc comment resolve "General/Notes/Meeting" 0f9e5c1a-...
    appf doc comment delete "General/Notes/Meeting" 0f9e5c1a-...

- `add` comments on the words `--on` (the first time they appear in the block; `--nth 2` for the
  second), or on all the text of the block without `--on`. The block needs text: a code block, an
  image or an empty paragraph is refused, as in the web app, before anything is sent. The server
  makes the comment, then appf marks the text with its id (the `comment-ids` mark of the web app).
  Access to comment on the page is enough. When the mark cannot be saved, the comment is deleted
  again; when that fails too, the error gives the id of the comment and the command that deletes it.
- `list` shows the threads as the panel does: the newest first, each with the text it is on and its
  replies, oldest first. `--show` is the panel's filter; the default is the open threads. A thread
  whose text was deleted from the page is not shown, as in the panel.
- `reply` to a reply goes into the same thread. A resolved thread takes no reply: open it with
  `resolve --reopen` first.
- `resolve` takes the first comment of a thread; a reply is refused.
- `delete` of the first comment of a thread also takes the mark off the text. The server keeps no
  copy to restore.
- They work on a row's body too (`row:<ROW_ID>`). The comments of the row itself, the ones under
  the fields when a row is open, are a different kind: see `appf db row comment`.

## Block actions

These commands do what the menus of the AppFlowy web app do to one block: the text toolbar (Text
color, Background color, Align), the block menu of the handle with six dots (Duplicate, Turn into,
Background color, Copy link to block; for a callout also Text color), the icon of a callout, the edge of an
image, which is dragged to resize it, the menus of a table and the arrow of a toggle. Each takes PATH and the
BLOCK_ID that `appf doc blocks --all` shows.

    appf doc text-color <PATH> <BLOCK_ID> <COLOR> [--match TEXT]
    appf doc text-background <PATH> <BLOCK_ID> <COLOR> [--match TEXT]
    appf doc block-background <PATH> <BLOCK_ID> <COLOR>
    appf doc callout-text-color <PATH> <BLOCK_ID> <COLOR>
    appf doc callout-icon <PATH> <BLOCK_ID> (EMOJI | --icon GROUP/NAME [--color COLOR] | --remove)
    appf doc font <PATH> <BLOCK_ID> <FONT>|default [--match TEXT]
    appf doc image-width <PATH> <BLOCK_ID> <PIXELS>|default
    appf doc align <PATH> <BLOCK_ID> left|center|right
    appf doc duplicate <PATH> <BLOCK_ID>
    appf doc turn-into <PATH> <BLOCK_ID> <KIND>
    appf doc table <PATH> <BLOCK_ID> [--header-row on|off] [--header-column on|off] [--row-color N=COLOR]... [--column-color N=COLOR]... [--column-width N=PIXELS]...
    appf doc toggle <PATH> <BLOCK_ID> --fold|--unfold
    appf doc columns <PATH> <BLOCK_ID> [--add MARKDOWN]... [--at N] [--ratios SHARES] [--notify]
    appf doc link <PATH> <BLOCK_ID>

    appf doc text-color "General/Notes/Meeting" 7eecf53097 rose --match "urgent"
    appf doc text-background "General/Notes/Meeting" 7eecf53097 mango
    appf doc block-background "General/Notes/Meeting" 7eecf53097 azure
    appf doc callout-text-color "General/Notes/Meeting" Yq3vLk0aPd jade
    appf doc callout-icon "General/Notes/Meeting" Yq3vLk0aPd --icon interface_essential/text-flow-rows --color blue
    appf doc font "General/Notes/Meeting" 7eecf53097 "Playfair Display"
    appf doc image-width "General/Notes/Meeting" N4dretsGTv 320
    appf doc align "General/Notes/Meeting" 7eecf53097 center
    appf --json doc duplicate "General/Notes/Meeting" 7eecf53097
    appf doc turn-into "General/Notes/Meeting" 7eecf53097 heading1
    appf doc table "General/Notes/Meeting" Tb4kQ9sLm1 --header-column on --row-color 1=lemon --column-width 0=143
    appf doc toggle "General/Notes/Meeting" Tg7hW2xPe3 --fold
    appf doc columns "General/Notes/Meeting" Cm5jR8vNd6 --add "### Friday"
    appf doc link "General/Notes/Meeting" 7eecf53097

### Commands at the same time

The settings of a block (the `data` of the block) are one text, which a command reads, changes and
writes back whole. So every `doc` command that changes blocks that are already on the page takes a lock
on the page before it reads it, and holds it until the server has accepted the write. One waits for the
other, and each change stays. `doc comment add/delete` mark the text, so they do the same, as does
`db view add/duplicate/move/rm` on a database that is inside a page. The commands that only add blocks (`doc append`, `doc add`, `doc image`, `doc video`) do not
need the lock.

- Commands that only read never take the lock or wait for it. Commands on different pages do not
  wait for each other.
- A command waits up to 60 seconds, then fails and changes nothing. A lock ends with its process,
  also one that was killed.
- When the configuration folder cannot be written, the command warns and goes on without the lock.
- **The lock covers the `appf` commands of one computer only**, and only those with the same
  configuration folder (the lock files are in its folder `locks`). The web app, another computer, or
  a command with another `APPF_CONFIG_DIR` or home folder does not wait: a setting that two of them
  change in one block at the same moment can still be lost.

### Colours

The four colour commands take the same names, those of the web app's colour menus: `default`,
`mauve`, `lavender`, `lilac`, `mallow`, `camellia`, `rose`, `papaya`, `mango`, `lemon`, `olive`,
`grass`, `jade`, `azure`, `iron`. Case does not matter. `default` takes the colour away.
`text-color` and `text-background` also take a colour of your own, `#RRGGBB` or `#RRGGBBAA`, as the
web app's custom colour does; a block background and the text colour of a callout take a name only.

| Command | What it stores, as the web app does |
|---|---|
| `text-color` | On the text: `font_color` (the colour of the light theme, for example `#cc4e4e` for rose) and `af_text_color` (the name of the colour in the web app's palette, for example `text-color-1`). The web app shows the palette colour of the theme in use. A colour of your own is stored as `font_color` `0xAARRGGBB`, with no `af_text_color`: `#RRGGBB` gives `0xffRRGGBB`, as the web app's custom colour picker for text stores it (AppFlowy-Web 0.22.6, `CustomColorPicker.tsx`, `rgbaToArgb`). |
| `text-background` | The same with `bg_color` and `af_background_color` (`#fad9d9` and `bg-color-1` for rose). A colour of your own `#RRGGBB` is stored as `0x99RRGGBB`, partly transparent, as the web app's picker for the background stores it (`BgColor.tsx` gives it the opacity `99`). `#RRGGBBAA` keeps its own opacity in both. |
| `block-background` | `bgColor` in the data of the block, for example `appflowy_them_color_tint13` for rose. |
| `callout-text-color` | `textColor` in the data of the callout block, the same values as `bgColor`, as the Text color item of a callout's menu stores it (AppFlowy-Web, `CalloutTextColor.tsx`). |

- Without `--match`, the colour goes on the whole text of the block. With `--match TEXT`, it goes on
  each place where the block holds TEXT, exactly, with capitals. When TEXT is not there, nothing is
  changed. The rest of the marks (bold, links) stay.
- The text colours work on every block with text, a code block too. A block background works on a
  paragraph, a heading, a quote, a list item, a to-do, a toggle, a callout and the table of contents.
  A callout and a table of contents are grey by default and have no `iron`; `default` gives them the
  grey back.
- `callout-text-color` works on a callout only. A callout without `textColor` shows its text in the
  colour that goes with its background; with it, the two can differ (an olive callout with jade
  text). `default` stores the grey of a new callout (`appflowy_them_color_tint10`), as Default in the
  web app's menu does, and there is no `iron`, which is that grey. It colours the whole callout;
  `text-color` colours characters, also inside a callout. `appf doc get <PATH> --format json` shows
  `textColor` and `bgColor` in the `data` of the block.
- To read the colours of text back, use `appf --json doc blocks <PATH> --all`: see
  [doc blocks](#doc-blocks).

### doc callout-icon

    appf doc callout-icon <PATH> <BLOCK_ID> (EMOJI | --icon GROUP/NAME [--color COLOR] | --remove)

Change the icon of a callout that is on the page, as a click on the icon does in the web app. Give
one emoji, an icon of the Icon tab with `--icon`, or `--remove`. The icons are named as for
`page icon --icon`, and the colours are the same twelve: `purple`, `rose`, `cyan`, `yellow`, `pink`,
`green`, `lime`, `indigo`, `gray`, `red`, `blue`, `orange`. Without `--color` the icon has the colour
that goes with the callout. A name that the web app does not have is refused, as for `page icon`, see
[icon names](../appf-folder/COMMANDS.md#icon-names). The text, the background and the text colour of the callout stay. Any other block is refused.

`icon` and `icon_type` in the data of the block hold it, as the web app stores them: the emoji with
`emoji`; `{"groupName": "...", "iconName": "...", "color": "0xFF409BF8"}` as a JSON text with `icon`;
an empty `icon` after `--remove`.

### doc font

    appf doc font <PATH> <BLOCK_ID> <FONT>|default [--match TEXT]

Set the font of the text of a block, as Font in the desktop app's text toolbar does, or only of the
places that hold the `--match` text, as with [the text colours](#colours). FONT is the name as Google
Fonts writes it, with its capitals and spaces, such as `Playfair Display`. The name is not looked
up: the apps show a font they do not know as the default one. `default` takes the font away. The
other marks of the text stay. A block without text is refused, and so is a name with characters
other than letters, digits, spaces, `-`, `_` and `.`.

The font is stored as `font_family` on the text. `appf --json doc blocks <PATH> --all` shows it in
`attributes`; Markdown has no form for it.

### doc image-width

    appf doc image-width <PATH> <BLOCK_ID> <PIXELS>|default

Set the width of an image block that is on the page, as dragging the edge of the image does in the
web app. PIXELS is a number above 0; decimals are kept and a whole width is stored as a whole number,
as with `doc image --width`. `default` takes the width away, so the image fills the width of the
text again. The block keeps its id, its file, its caption and its alignment; a stored `height` is
removed, as the web app's resize removes it, and the height follows the width. Any other block is
refused, and so is a width the image has already (nothing is sent then). With `--json` the answer
has `width` (`null` after `default`) and `changed`.

### doc align

Stores `align` (`left`, `center` or `right`) in the data of the block. It works on a paragraph, a
heading, a quote, a list item, a to-do, a toggle and a callout, as the Align button of the web app,
and on an image, a video and a PDF, as the Align item of their toolbar or block menu; not on a code
block. When the
block is aligned so already, nothing is sent. `doc image` and `doc add image` make a centred image.

### doc duplicate

Puts a copy of the block, with the blocks inside it, right after the block, inside the same parent,
as Duplicate in the web app. The copies get new ids: the command prints the id of the copy; with
`--json`, `ids` maps each old id to the id of its copy. The text keeps its marks and colours; marks
of comments are not copied, as in the web app.

- Refused, with nothing changed: the page itself (use `appf page duplicate`); a row, a cell or a
  column of a table or of columns, which the web app copies only with the whole table; and a block
  that is or holds a sub-page or a database, because the web app copies that page or database too.

### doc turn-into

Changes the kind of a block of text and keeps its text, as Turn into in the web app. KIND is one of
the kinds of the web app's menu: `text`, `heading1`, `heading2`, `heading3`, `bulleted-list`,
`numbered-list`, `todo`, `toggle-list`, `quote`, `callout`, `code`.

- The block gets the data the web app gives a new block of that kind: `{"level":1}` for a heading 1,
  `{"checked":false}` for a to-do, `{"collapsed":false}` for a toggle, `{"language":"plaintext"}` for
  code, and the web app's default icon for a callout. Other data, such as an alignment or a
  background colour, is dropped, as in the web app.
- The block keeps its id, unless it holds blocks and becomes a heading or a code block, which cannot
  hold blocks. Then, as in the web app, the blocks inside it move out to follow it, and the block and
  those blocks get new ids: the command prints the new id; with `--json`, `ids` maps old to new.
- Only a block with text turns: a paragraph, a heading, a quote, a list item, a to-do, a toggle, a
  callout or a code block. When the block is that kind already, nothing is sent.

### doc table

Sets what the menus of a table set in the web app. BLOCK_ID is the id of the table, not of a cell.
Rows and columns are counted from 0: row 0 is the first row, the header row when that is on. Give at
least one option; `--row-color`, `--column-color` and `--column-width` can be given once for each row
or column. What is not named stays as it is.

| Option | In the web app | What it stores in the data of the table |
|---|---|---|
| `--header-row on\|off` | menu of the first row, Header row | `enable_header_row` |
| `--header-column on\|off` | menu of the first column, Header column | `enable_header_column` |
| `--row-color N=COLOR` | menu of a row, Color | `row_colors`, for example `{"1": "bg-color-5"}` for lemon |
| `--column-color N=COLOR` | menu of a column, Color | `column_colors`, the same values |
| `--column-width N=PIXELS` | drag the right edge of a column | `column_widths`, for example `{"0": 143.4}` |

- COLOR is a name of [Colours](#colours), without a colour of your own. The menu of the web app has nine of
  them under other names: Purple is `mauve`, Violet `lilac`, Pink `camellia`, Orange `papaya`, Yellow
  `mango`, Olive `olive`, Green `grass`, Teal `jade` and Blue `azure`. `default` takes the colour away.
- PIXELS is 120 or more, the narrowest column the web app makes; decimals are kept. `default` takes
  the width away: the column is then 160 pixels wide.
- A row or a column that the table does not have is refused, and nothing is changed. When the table has
  the settings already, nothing is sent. With `--json`, `data` holds all settings of the table.
- `appf doc get <PATH> --format json` shows the settings in the `data` of the `simple_table` block.

### doc toggle

Folds (`--fold`) or unfolds (`--unfold`) a toggle list or a toggle heading, as a click on its arrow in
the web app does: it stores `collapsed` in the data of the block. The blocks inside stay; `doc get`
prints them, folded or not. `doc add` with `--collapsed` adds a toggle that is folded from the start.
A toggle that is so already is left as it is, and nothing is sent. With `--json` the answer has
`collapsed` and `changed`.

### doc columns

Adds columns to a columns block that is on the page, and sets how wide its columns are. BLOCK_ID is the
id of the `simple_columns` block. Give `--add`, `--ratios` or both.

- `--add MARKDOWN` adds a column with that content, and `--add ''` an empty one. Give it once per new
  column. The new columns go to the right of the last one, or from place `--at N` on (0 is the left). As
  when a block is dragged beside a column in the desktop app, a new column gets an equal share of the width
  and the others shrink in proportion. A column that would get narrower than 0.1, the smallest share `--ratios`
  takes, stays at 0.1, and the wider columns give up the difference. A columns block takes at most 10 columns.
- `--ratios 0.5,0.25,0.25` gives the share of the width of every column, from left to right, the new ones
  too. Each is stored as `ratio` in the data of its `simple_column`, as given. A share is 0.1 or more, as
  when the line between two columns is dragged, and together they add up to about 1 (0.9 to 1.01, so that
  rounded shares pass).
- To move a block that is on the page into the new column, use `doc move-block --into` with the id of the
  column.
- With `--json`, `added` holds the ids of the new columns, and `columns` the id and `ratio` of every one.

### doc link

Prints the link to the block, as Copy link to block in the web app:
`SERVER/app/WORKSPACE_ID/PAGE_ID?blockId=BLOCK_ID`. SERVER is the address of the server, and
`https://appflowy.com` for AppFlowy's own cloud (`https://beta.appflowy.cloud`). The web app opens the
page and scrolls to the block. With `--json`, the link is in `link`. A `row:<ROW_ID>` is refused: the
body of a row has no page address of its own.

## Rows: `row:<ROW_ID>`

Every `doc` command except `doc link` takes `row:<ROW_ID>` in place of PATH. It names the body of a database row: the
page you see when you open the row. `appf db rows <DATABASE>` lists the row ids.

- A command that writes makes the body first when the row has none, and marks the row as having
  content.
- A row without a body (`"has_doc": false` in `appf db row get`) reads as an empty page: `doc get`
  prints nothing and `doc blocks` lists no block. `doc get --format json` says that the row has no
  body yet. A row id that names no row is refused with "No row ROW_ID".
- `doc add` refuses `sub-page` and the database kinds on a row.

```bash
appf doc video row:a0000008-0000-4000-8000-000000000008 --file run.mp4 --name "Run on Ubuntu"
appf doc blocks row:a0000008-0000-4000-8000-000000000008
```

## doc add

Add one block of the kind that a "/" menu item of the AppFlowy apps makes, and print the new block
id. TEXT is the text of the block; Markdown marks such as `**bold**`, `<u>underline</u>`,
`~~strikethrough~~` and `[a link](https://...)` work. `--index` sets the top-level position (0 is the top); the default is the end.
`--smart-symbols` turns `->`, `=>` and `--` in the text into →, ⇒ and —, as in `doc append`; a
code block keeps its text as written.
[SLASH.md](SLASH.md) lists every "/" item, the block it makes, and the items that are not here.

    appf doc add <PATH> <KIND> [TEXT] [--index N] [options of the kind]

| KIND | Options | What it adds |
|---|---|---|
| `text`, `heading1`..`heading3`, `bulleted-list`, `numbered-list`, `quote` | TEXT | A block with that text. |
| `todo` | TEXT, `--checked` | A to-do item, ticked with `--checked`. |
| `toggle-list`, `toggle-heading1`..`toggle-heading3` | TEXT, `--collapsed` | A line that folds what is under it; folded from the start with `--collapsed`. [`doc toggle`](#doc-toggle) folds one that exists. |
| `callout` | TEXT, `--icon EMOJI`, or `--icon GROUP/NAME` with `--color COLOR` | A callout. The `--icon` is one emoji, or an icon of the web app's Icon tab such as `interface_essential/text-flow-rows`, named and coloured as for [doc callout-icon](#doc-callout-icon), which changes the icon later. A GROUP/NAME the web app does not have is refused, see [icon names](../appf-folder/COMMANDS.md#icon-names). A joined emoji (👨‍👩‍👧), a flag, a keycap (1️⃣) or an emoji with a skin tone or `U+FE0F` counts as one. Two emoji, letters (`café`, `:smile:`) or an emoji with a letter are refused, and nothing is written. |
| `code` | TEXT, `--file F` or `-` for standard input; `--language LANG` | A code block. The text is kept as it is. |
| `mermaid` | TEXT or `--file F` | A code block with the language `mermaid` (web app). |
| `divider`, `outline` | none | A divider line; the table of contents of the page. |
| `math` | `--formula F` or TEXT | A math equation block. |
| `image`, `video` | `--url URL` or `--file LOCAL`; `--width PIXELS` for an image (decimals are kept); `--name` for a video | The same blocks as `doc image` and `doc video`. Without a source: an empty block, see below. |
| `file` | `--url URL` or `--file LOCAL`, `--name NAME` | A file attachment, for any file, a PDF too. `--file` uploads into the document's storage. Without a source: an empty block. |
| `audio` | `--url URL` or `--file LOCAL`, `--name NAME` | An audio player, as the web app's Audio item: .mp3, .mpga, .wav, .ogg, .flac, .aac, .wma, .alac, .aiff or .m4a. Without a source: an empty block. |
| `pdf` | `--url URL` or `--file LOCAL`, `--name NAME` | A PDF shown in the page, as the web app's PDF Embed item: a .pdf only. Without a source: an empty block. |
| `bookmark`, `embed` | `--url URL` | A link preview card; an embedded link. An address without `https://` or `http://`, such as `www.example.com`, gets `https://` in front, as a browser does; text that is no web address is refused. |
| `gallery` | `--url URL` and `--file LOCAL`, each any number of times | A photo gallery. The database shown as a gallery is `gallery-database`. |
| `columns` | `--count 2..10` (the same as `--cols`), `--text MARKDOWN` once per column | Columns side by side. Each `--text` is the content of one column, from left to right. A column without text holds one empty paragraph. |
| `table` | a Markdown table as TEXT, `--file F` or `-` for standard input; or `--rows R`, `--cols C` (default 2 by 2) | A table. From Markdown: the first row is the header row, and the cells keep bold text and links. With `--rows` and `--cols`: empty cells and no header row. [`doc table`](#doc-table) changes the headers, colours and widths. |
| `sub-page` | TEXT or `--name NAME` | A new page under this one, and the block that shows it. |
| `page-link` | `--page PATH`, TEXT before it | A paragraph with a link to a page. |
| `date` | `--date YYYY-MM-DD[THH:MM]` (default today), `--reminder WHEN`, TEXT before it | A paragraph with a date, and a reminder if asked; the reminders that need a time need `THH:MM`. A time takes `Z` or an offset such as `-05:00`; without one it is stored with the offset of this computer's time zone. |
| `inline-math` | `--formula F`, TEXT before it | A paragraph with an inline formula. |
| `grid`, `board`, `calendar`, `timeline`, `dashboard`, `list`, `gallery-database`, `feed`, `chart` | TEXT or `--name NAME` | A new database inside the page. The server puts the view in it and names that view after its kind, for example `Grid`: `created_view_id` is the view, and the name is on the database above it in `appf ls`. |
| `linked-grid`, `linked-board`, `linked-calendar`, `linked-timeline`, `linked-dashboard`, `linked-list`, `linked-gallery`, `linked-feed`, `linked-chart` | `--db PATH`, `--name NAME` | A new view of an existing database, shown inside the page. |

`page-link`, `date` and `inline-math` put their item at the end of the line. To put one anywhere in a
line, write it in TEXT of `text` (or any other text kind), as shown in [Mentions, dates and formulas
inside a line](#mentions-dates-and-formulas-inside-a-line). `--notify` sends a notification to the
members the text mentions.

An option that does not go with the kind is refused before anything is sent. `--db` takes the path
or view id of a database, or a database id (`appf db list`). `sub-page` and the database kinds
create a page first; they do not work on a row body (`row:<ROW_ID>`).

- **Dashboard.** `dashboard` makes a database with a grid, and next to it an empty dashboard, which the
  page shows. `linked-dashboard` makes an empty dashboard of the database `--db`. When `--db` names a
  dashboard (its view id, or its path), the new one starts as a copy of it, as in the web app: the same
  rows of widgets and global filters, and its own copies of the views those widgets own (a table or
  chart made on that dashboard), next to the originals. A widget that shows a view of its own database
  tab stays shared. Widgets are added in the app.

      appf doc add "General/Report" linked-dashboard --db "General/Sales/Dashboard"
- **When a database is not confirmed.** If the connection breaks while the server makes a database of
  the newer kinds (`timeline` to `chart`, and their linked forms), `appf` does not ask again, because
  that could make a second one. The message says how to look for it and how to remove it.
- **Table.** A Markdown table has a header row, a line of dashes, then the rows. A short row is
  filled with empty cells. `<br>` splits a cell into lines, and a line that starts as a list item or
  a to-do is one in the cell, as in `doc append`. The limit is 100 rows and 50 columns. Text that is not exactly one
  Markdown table is refused, and so is a Markdown table together with `--rows` or `--cols`.
- **Columns.** The default is 2 columns, or one column per `--text`. A `--text` can hold several
  Markdown blocks (a heading, a list, ...). More `--text` than columns is refused, and so are more than 10
  columns. [`doc columns`](#doc-columns) adds a column later and sets the widths.
- **Empty image, video, audio, file or PDF.** Without `--url` and `--file` these kinds make the empty
  block that the "/" menu of the web app makes, with the box to pick a file in the app, for example for
  a template. `--width` and `--name` need a source.
- **Empty first paragraph.** A new page, and a new row body, holds one empty paragraph. When that
  is all the page holds, `doc add`, `doc append`, `doc image` and `doc video` put the new content in
  its place, as the apps' "/" menu does. `--json` then also prints `replaced_empty_paragraph`.
  An empty line added on purpose (for example by `doc add <PATH> text ""`) stays: `appf` knows the
  first paragraph of a new page by its id, which the server makes from the id of the page. To keep
  that paragraph too, give `doc add`, `doc image` or `doc video` `--keep-empty-start`: the new block
  then goes below it, or at `--index`. The empty paragraph of a copy made with `page duplicate` has
  the id of the original, and an older server can give another id: the paragraph then stays, as an
  added line does. Use `doc append --replace-blank`, or `doc rm-block`.

    appf doc add "General/Notes/Meeting" heading2 "Decisions"
    appf doc add "General/Notes/Meeting" todo "Send the **minutes**" --index 0
    appf doc add "General/Notes/Meeting" heading1 "Overview" --keep-empty-start
    appf doc add "General/Notes/Meeting" callout "Read this" --icon interface_essential/text-flow-rows --color blue
    appf doc add "General/Notes/Meeting" image
    appf doc add "General/Notes/Meeting" bookmark --url www.example.com
    appf doc add "General/Notes/Meeting" code --language rust --file src/main.rs
    cargo --version | appf doc add "General/Notes/Meeting" code -
    appf doc add "General/Notes/Meeting" file --file report.pdf --name "Report"
    appf doc add "General/Notes/Meeting" pdf --file report.pdf
    appf doc add "General/Notes/Meeting" audio --file interview.mp3
    appf doc add "General/Notes/Meeting" table --rows 3 --cols 4
    appf doc add "General/Notes/Meeting" table --file prices.md
    printf '| Item | Price |\n| --- | --- |\n| **Tea** | 2 |\n' | appf doc add "General/Notes/Meeting" table -
    appf doc add "General/Notes/Meeting" columns --text "Left **side**" --text "Right side"
    appf doc add "General/Notes/Meeting" columns --count 3
    appf doc add "General/Notes/Meeting" page-link "See " --page "General/Notes/Plan"
    appf doc add "General/Notes/Meeting" text 'See @[Plan](General/Notes/Plan) for the details.'
    appf doc add "General/Notes/Meeting" date "Call " --date 2026-12-24T09:00 --reminder oneHourBefore
    appf doc add "General/Notes/Meeting" linked-grid --db "QA/Bugs"
    appf --json doc add "General/Notes/Meeting" sub-page "Action items"

## note
`appf note list`, `appf note search <TEXT>`, `appf note get <ID>`, `appf note add [--content TEXT | --file F]`,
`appf note set <ID> [--content TEXT | --file F]`, `appf note rm <ID> --yes`

The quick notes of the pen button at the bottom of the web app's sidebar. They belong to you and
the workspace, and are not pages. `list` shows the newest first, with the first line as the title, as
the web app does. `get` prints a note as Markdown; with `--json` it prints the stored blocks. `add`
and `set` take Markdown as `doc append` does, from `--content`, `--file` or standard input; `set`
replaces the whole note. `rm` needs `--yes`: a deleted note does not go to the trash.

`add` makes the note as the web app does: first with one empty line, then it writes the text into
it. So the note's last change is later than its creation, and the web app keeps it when the note is
opened and left: it deletes a note whose two times are the same as a new note left empty.

`search` lists the notes that hold TEXT, as the search of the quick notes panel does. The server
matches the text as written, capitals too: `bread` finds "banana bread", `Bread` does not. The
server needs its search service (`appflowy_search`) for it; without that service it says that search
is unavailable, and `appf` says so.

    appf note add --content $'Shopping list\n\n- milk\n- [ ] call **Sam**'
    appf note list
    appf note search milk
    appf note rm a0000009-0000-4000-8000-000000000009 --yes
