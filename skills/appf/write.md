# Write and edit

## Pick the command

| To do this | Run |
|---|---|
| Make a page with content | `appf save <PARENT> <TITLE> --file F` |
| Add to the end of a page | `appf doc append <PATH> [TEXT]` |
| Change the text of one block, or tick a to-do | `appf doc set-text` |
| Add a block at a place | `appf doc add ... --index N`, see [blocks.md](blocks.md) |
| Move a block | `appf doc move-block` |
| Copy a block below itself; change its kind; get its link | `appf doc duplicate`, `doc turn-into`, `doc link` |
| Colour text, colour a block, align a line, an image, a video or a PDF | `appf doc text-color`, `doc text-background`, `doc block-background`, `doc align` |
| Give a callout its own text colour, or another icon | `appf doc callout-text-color`, `doc callout-icon` |
| Set the font of text | `appf doc font` |
| Read the colours and marks of text back | `appf --json doc blocks <PATH> --all` |
| Set the headers, colours and widths of a table; fold a toggle; add a column or set column widths | `appf doc table`, `doc toggle`, `doc columns`, see [blocks.md](blocks.md) |
| Change the width of an image on the page | `appf doc image-width`, see [files.md](files.md) |
| Remove blocks | `appf doc rm-block` |
| Make an empty page or a new database | `appf page create <PARENT> <NAME> --layout grid` |

`save` and `doc append` read Markdown from `--file F` or standard input, or as text: `doc append PATH
TEXT`, and `save PARENT TITLE --content TEXT`. They do not upload local images: use `appf import` for Markdown with images, or [files.md](files.md).
`_italic_` and `__bold__` work as `*italic*` and `**bold**`, and `+ ` starts a bulleted item as
`- ` does. `<u>text</u>` underlines and `~~text~~` strikes through; `` `code` `` and
`[text](https://example.com)` work too. Other spellings of underline (`++text++`, `<ins>`) stay text. Write `\_` for an underscore that must stay text where it could read as a mark.
Lines with no blank line between them make one paragraph (consecutive `> ` lines one quote); put a
blank line between blocks. Only spaces and tabs are blank: a line of a no-break space is a paragraph.
A line of only `&nbsp;` is an empty paragraph; `doc get` writes empty paragraphs so.
One space after `#`, `1.`, `-`, `- [ ]` or `>` ends the marker (a tab too after `#` and `1.`); more
spaces or tabs are the start of the text: `##  Title` is the heading ` Title`.
In a table cell, `<br>` splits lines, and `- [ ] task`, `- item` or `1. item` after `<br>` is a to-do
or list item in the cell: `| Mon | - [ ] call<br>- [ ] write |`.

The web app turns `->`, `=>` and `--` into →, ⇒ and — while you type, not when you paste. `appf`
keeps them as written. Add `--smart-symbols` to `save`, `doc append` or `doc add` to get the
characters of typing; code, formulas and web addresses stay as written.

Make a page that has content with `save`, in one step.

## Edit one block

1. Get the id: `appf doc blocks <PATH> --all`.
2. Get the full text with its marks: `appf doc get <PATH>`.
3. Write the whole new text. `set-text` replaces all of it, so carry over the bold, the links and
   the parts that stay.

```bash
appf doc set-text "General/Notes/Meeting" 7eecf53097 "The **new** plan"
appf doc set-text "General/Notes/Meeting" MjMt60s-4r --checked true      # only the tick
```

The block keeps its id, its kind and the blocks inside it. To change the kind, use `doc turn-into`.
`set-text` takes one line; a code block takes several, and it drops the colours of the text.

Write mentions and formulas as `doc get` prints them, anywhere in the line; `doc append` and
`doc add` read them too:

```bash
appf doc set-text "General/Notes/Meeting" 7eecf53097 'See @[Plan](General/Plan) by @[24 Dec](date:2026-12-24) for $a^2$'
```

| Write | For |
|---|---|
| `@[Plan](General/Plan)` or `@[Plan](VIEW_ID)` | a page |
| `@[Plan](subpage:General/Plan)` | a page, as a sub-page mention (`@` menu, Create sub-page); make the page first |
| `@[Example](https://example.com)` | a web address |
| `@[Ada](person:ada@example.com)` | a member, by email, name or id |
| `@[24 Dec](date:2026-12-24)`, `date:2026-12-24T09:00`, `date:START/END` | a date |
| `@[Call](date:2026-12-24T09:00?reminder=oneHourBefore)` | a date with a reminder |
| `$a^2$` | a formula |

`\@` and `\$` write the signs themselves. A text that holds fewer mentions or formulas than the block
holds is refused; so is a block with one that set-text cannot write (a database row), and
a block whose text has comments on it (the comments would lose their text and leave the Comments
panel). `--replace-all` drops them: use it only when the user agreed to lose that. A reminder notifies the
user who set it: set one only when asked, and remove it by writing the date without `?reminder=`.
A time without `Z` or an offset is taken in the time zone of this computer and stored with its
offset: when the user is in another zone, write their offset (`date:2026-12-24T09:00-05:00`).
A mention of a page path or id that is not in the workspace is refused before anything is written.
Mentioning another member shows it to them; `--notify` also notifies them: pass it only when asked.

## Move a block

```bash
appf --json doc move-block "General/Notes/Meeting" 7eecf53097 --after MjMt60s-4r
```

The moved block and the blocks inside it keep their ids, so links, block mentions and comments
still find them. (The web app gives them new ids when it drags a block; appf does not.)

The move is two changes: take out, then put back. If the command fails saying the block is missing
from the page, the error prints the missing blocks as JSON; their text is still in the page. Tell
the user, and add the blocks back at the new place (`doc add`, then `doc move-block --into` for
children) before you go on. Do not run the move again: the block is no longer at its old place.

## Style, copy and link a block

```bash
appf doc text-color "General/Notes/Meeting" 7eecf53097 rose --match "urgent"   # or the whole text
appf doc text-background "General/Notes/Meeting" 7eecf53097 mango
appf doc block-background "General/Notes/Meeting" 7eecf53097 azure
appf doc callout-text-color "General/Notes/Meeting" Yq3vLk0aPd jade            # a callout only
appf doc callout-icon "General/Notes/Meeting" Yq3vLk0aPd 💡                       # or --remove
appf doc callout-icon "General/Notes/Meeting" Yq3vLk0aPd --icon interface_essential/text-flow-rows --color blue
appf doc font "General/Notes/Meeting" 7eecf53097 "Playfair Display" --match "Plan" # default takes it away
appf doc align "General/Notes/Meeting" 7eecf53097 center
appf doc turn-into "General/Notes/Meeting" 7eecf53097 heading1
appf --json doc duplicate "General/Notes/Meeting" 7eecf53097
appf doc link "General/Notes/Meeting" 7eecf53097
```

- Colours are the web app's names: `default` (no colour), `mauve`, `lavender`, `lilac`, `mallow`,
  `camellia`, `rose`, `papaya`, `mango`, `lemon`, `olive`, `grass`, `jade`, `azure`, `iron`. The two
  text commands also take `#RRGGBB`.
- `--match` is exact, with capitals, and colours every place the text is in the block.
- `doc callout-text-color` sets the text colour of a whole callout (`textColor` in its data), by
  name only; `default` is the grey of a new callout. Without it the text follows the background.
- `doc font` takes the name as Google Fonts writes it and does not look it up. It is `font_family` in
  the `attributes` of the text.
- `doc get` does not show colours, fonts or alignment. `appf doc get <PATH> --format json` shows the
  alignment, the block background and a callout's text colour (`align`, `bgColor` and `textColor`
  in the `data` of the block), but not the colours of text: it holds the text without its marks.
- Read the colours of text with `appf --json doc blocks <PATH> --all`. A block with text has `text`,
  its pieces in order: `insert` is the characters, `attributes` the stored marks (`bold`, `italic`,
  `underline`, `strikethrough`, `code`, `href`, `font_color`, `bg_color`, `font_family`, ...). A coloured piece also
  has `text_color` or `text_background`, the colour as the two text commands take it:

  ```bash
  appf --json doc blocks "General/Notes/Meeting" --all |
    jq -r '.blocks[] | .id as $id | .text[]? | select(.text_color or .text_background)
           | [$id, .insert, .text_color // "", .text_background // ""] | @tsv'
  ```

  To copy a colour, run `appf doc text-color <PATH> <BLOCK_ID> <text_color> --match <insert>` on the
  copy, then read the copy the same way and compare. A colour that has neither key was stored by
  another app in a form appf cannot write: its value is in `attributes`.
  `appf --json export <PAGE> -o FILE` only counts colours, as `colour` under `losses`.
- `doc align` also puts an image, a video or a PDF left, centre or right. `doc image` and
  `doc add image` make a centred image; align it after.
- `doc duplicate` gives the copy and the blocks inside it new ids: take `block_id` and `ids`.
- `doc turn-into` keeps the id, except when a block that holds blocks becomes a heading or code:
  then the blocks inside move out after it, and all of them get new ids.

## Write in the middle of a page

`doc add --index N` counts top-level blocks; 0 is the top. It adds one block for each call, so raise
N by one each time. `index` in `doc blocks` gives the position.

On a new page, which holds one empty paragraph, `doc append`, `doc add`, `doc image` and `doc video`
put the new content in its place. An empty line that was added, for example with
`doc add <PATH> text ""`, stays, and the content goes below it. `doc append --replace-blank` puts the
text in place of all the blank lines of a page that holds nothing else. `--keep-empty-start` (`doc add`,
`doc image`, `doc video`) keeps the empty paragraph of a new page too.

To put a block inside another (a list item under a list item, text under a toggle):

1. `appf --json doc add <PATH> bulleted-list "..."` (or `text`, `todo`, ...) and take `block_id`.
2. `appf doc move-block <PATH> <BLOCK_ID> --into <PARENT_BLOCK_ID>`.

## Replace all the content of a page

There is no single command. This removes content for good, so the user must have asked for it.

First look at what the page holds: `appf doc blocks <PATH> --all` and `appf doc get <PATH>`.
Embedded databases, sub-pages, columns, files and mentions cannot be put back from Markdown. When
there are some, name them to the user and ask which to keep. Removing the block of a database or a
sub-page leaves that page in `appf tree`, under this page, with its content. Tell the user about
such pages.

Then add the new text before removing the old, and stop at the first failure:

```bash
page="General/Notes/Meeting"
keep=$(mktemp -d) && echo "copy of the old page: $keep" &&
appf doc get "$page" > "$keep/before.md" &&
appf --json doc blocks "$page" > "$keep/blocks.json" &&
jq -r '.blocks[].id' "$keep/blocks.json" > "$keep/old-ids" &&
appf doc append "$page" --file new.md &&
xargs -r appf doc rm-block "$page" -- < "$keep/old-ids"
```

**On an empty page, run `doc append --replace-blank` alone.** The new text takes the place of the
blank lines there, so the last step would find nothing to remove and fail.

To keep a block, take its id out of `old-ids` before the last step. When a step fails, read the page
before you go on: running it all again adds the new text twice.

## When `doc append` stops halfway

It sends one block at a time. `Append stopped after 3 of 8 block(s)` means that the first three are
on the page. Send the rest only.

## Pages

```bash
appf page rename "General/Notes" "Journal"
appf page move "General/Notes" "General/Archive" --after "General/Archive/Old"
appf page duplicate "General/Notes"
appf page trash "General/Notes"
appf page restore <VIEW_ID>
```

- `page move` puts the page first under its new parent unless you give `--after`. `page create`
  does the same for a new page of any kind, and takes `--after` too. `--after` takes the name of a
  page right under that parent (`--after Old`), its full path or its view id.
- `page duplicate` does not print the new id. Find it with `appf ls` on the parent.
- `page restore` and `page delete` take the view id: a page in the trash has no PATH. `page trash`
  prints it, and `appf trash list` shows it later.
- `page trash` covers "delete this page": the user can still take it back. `page delete <VIEW_ID>
  --yes` is for good, and works only on a page already in the trash.

## Icon, cover and Favorites

```bash
appf page icon "General/Notes" 🚀
appf page icon "General/Notes" --icon artificial_intelligence/ai-chip-spark --color green
appf page icon "General/Notes" --file logo.png      # or --url https://..., or --remove
appf page cover "General/Notes" blue                # a colour, gradient1..gradient10, --file, --url, --remove
appf page favorite "General/Notes"                  # unfavorite takes it out
appf page favorites
appf db row favorite "QA/Bugs" <ROW_ID>             # a row; --remove takes it out
```

A `--icon GROUP/NAME` that the web app does not have is refused, here, on a space and on a callout.
The names are in `/af_icons/icons.json` of the server.

- `page info` shows the icon, the cover and `favorite: yes`.
- `page rename` drops the icon of the page: set it again with `page icon` after a rename.

## Lock, width and versions

```bash
appf page lock "General/Notes"                     # unlock undoes it
appf page width "General/Notes" full               # default, full, or 480 to 1920 pixels
appf page history "General/Notes"                  # the saved versions, newest first
appf page history "General/Notes" --show <VERSION> # one version as Markdown
appf page restore-version "General/Notes" <VERSION>
```

- These work on document pages only, as in the web app.
- The `doc` commands that change text refuse a locked page; comments still work. Unlock the page
  only when the user asks to change it.
- "is shared with you to read, not to edit" means that the user is a guest there without "can edit":
  the person who shared the page can give it.
- A restore keeps the text the page had as a new version. A page often has no versions: the
  server saves none on its own.

## Comments

```bash
appf doc blocks "General/Notes"
appf doc comment add "General/Notes" <BLOCK_ID> "Which date?" --on "next week"
appf doc comment list "General/Notes"
appf doc comment reply "General/Notes" <COMMENT_ID> "The 12th."
appf doc comment resolve "General/Notes" <COMMENT_ID>
appf doc comment delete "General/Notes" <COMMENT_ID>
```

- A comment goes on text in one block: the words of `--on`, or all the block's text without it.
  `--nth 2` takes the second time the words appear. Take the block id from `doc blocks`.
- `list` shows the open threads; `--show resolved` or `--show all` shows the others. The ids for
  `reply`, `resolve` and `delete` come from there.
- `resolve` takes the first comment of a thread. Deleting it also removes the mark on the text, and
  cannot be undone: ask the user first.
