# Find and read

## Find a page

| You know | Run |
|---|---|
| The path | Use it directly. |
| The space or the parent | `appf ls "General"`, or `appf tree "General" --depth 2` |
| Part of the name | `appf --json tree`, then filter (below) |
| Words in the text | `appf search "release notes" --limit 5` |

`ls` with no PATH lists the spaces. Give `tree` a PATH or a `--depth`: a whole workspace can be
very long.

`search` looks at page text and prints a view id and a preview, not a name.
`appf page info <VIEW_ID>` gives the name, the type and the parent. New text takes a minute or more
to show up in `search`, so an empty result does not prove that the text is missing.

Find pages by name:

```bash
appf --json tree | jq -r '.. | objects | select(.name? // "" | test("meeting"; "i")) | "\(.view_id)  \(.name)"'
```

The tree goes 10 levels deep. Below that, use view ids.

## Read a page

The type in `ls` and `tree` says how:

| Type | Read it with |
|---|---|
| `page` | `appf doc get <PATH>` |
| `grid`, `board`, `calendar`, `timeline`, `dashboard`, `list`, `gallery`, `feed`, `chart` | `appf db rows <PATH>`, see [database.md](database.md) |
| `space` | `appf ls <PATH>` |

`doc get` prints Markdown. Blocks that Markdown cannot show appear as HTML comments that name them,
for example `<!-- outline: ... -->`, so treat the Markdown as a view of the page and not as a
perfect copy. Mentions print as `@[Name](VIEW_ID)`, `@[24 Dec](date:2026-12-24)` and so on, and
formulas as `$a^2$`, the form that writes them back (see [write.md](write.md)). `--format json` gives the structure with plain text only: bold, links and mentions are
missing there. `appf --json doc blocks <PATH> --all` gives every block with `text`, the pieces of its
text with their marks and colours (see [write.md](write.md#style-copy-and-link-a-block)).

The body of a database row is a document: `appf doc get row:<ROW_ID>`.

Several pages at once: `appf export`, see [export-import.md](export-import.md).

## Get block ids

Editing one block needs its id.

```bash
appf doc blocks "General/Notes/Meeting" --all          # nested blocks too, indented
appf --json doc blocks "General/Notes/Meeting" --all   # index, depth, id, type, parent, preview, text
```

`preview` is cut at 60 characters. Take the full text from `doc get`, or from `text` in the JSON,
which holds it in pieces with their marks and colours.
