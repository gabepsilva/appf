# appf-sync commands

Markdown export and import. Both take `--json` for a JSON answer.

## export

Usage: `appf export [PATH] -o <DEST>`

Writes pages as Markdown files.

- No PATH: the whole workspace goes into the folder DEST.
- A space, or a page with children: that part goes into the folder DEST. A page with children
  becomes a folder, and its own text goes into `README.md` inside it.
- A page without children: one `.md` file. If DEST is a folder, the file goes inside it. A DEST
  that ends with `/` is a folder: `-o out/` makes the folder `out` when it is missing and writes
  `out/Page.md`. When `out` is a file, `-o out/` is refused.
  `.md` is added to DEST when it has no `.md` or `.markdown` ending. An existing file is never
  overwritten: a ` (2)` name is used instead. The file is always a new file: appf does not write
  through a symbolic link that waits at that name, and it stops with an error instead.
- In a folder export, a page file or `.appflowy-export-manifest.json` that is a symbolic link is
  replaced by a plain file when it is written. The file the link pointed to is left as it was. A
  symbolic link inside DEST that stands where a page folder belongs is not followed: that page and
  the pages below it are not written, the link is reported as a failure, and the rest of the export
  goes on. Remove or rename the link, or export into a new folder. DEST itself may be a link.

Inline formatting (bold, italic, code, links), tables, nested lists, to-dos and math come through.
Databases of every kind and chats are skipped and reported. A page that cannot be fetched is
reported, and the rest of the export goes on. Up to 8 pages are fetched at once.

The DEST folder must be new or empty. The one exception: a folder that holds an earlier
export of the same workspace (its `.appflowy-export-manifest.json`). Then only pages whose text
changed since are written again, each over its own earlier file. You can export different pages into
the same folder one after the other. Two pages whose names differ only in capital letters get
different file names, so the folder can be copied to any disk. For the same reason a name that
Windows reserves gets an underscore: a page `CON` goes to `CON_.md`. A file that an earlier export
wrote keeps its name.

Every page is fetched in every run, also when AppFlowy shows no new edited time: the server does
not raise that time for each change. `unchanged` means that the page has the same text as at the
last export, and its file is not touched. A page that cannot be fetched is a failure, never
`unchanged`; its earlier file stays.

When you change an exported file by hand:

- while the page in AppFlowy keeps its text, your file stays as it is, and the page counts as
  `unchanged`. Delete the file to get the text of the page back;
- when the page changed too, the page is written to the file, and your text is kept beside it as
  `Page.md.local-copy` (then `Page.md.local-copy-2`, and so on). A warning names both files.

The manifest keeps a digest of each text for this. A manifest of an earlier version has none. The
first run with such a manifest writes each page whose file differs from AppFlowy, and keeps a
`.local-copy` only of a file that was changed after that manifest was saved. If you changed files by
hand and exported again with the earlier version since, copy them first.

The summary says how many pages were written, skipped and failed. When a page failed, the command
ends with an error, also when other pages were written. Run it again when the cause is gone.

Markdown cannot hold everything AppFlowy can. Think of this before you use an export as a backup:
an export followed by an import does not bring back

- the kind of toggles, callouts and columns (their text stays, as plain blocks);
- the kind of videos, files, link previews, photo galleries, sub-pages and embedded databases (they
  become links or images);
- mentions of a sub-page or of a database row (they become text), and the name shown on a mention
  of a web address. Mentions of a page, a web address, a member, a date and a reminder, and inline
  formulas, are written as `@[..](..)` and `$..$` and come back;
- colours, fonts, text sizes, alignment, right-to-left direction, and comments on text;
- the size, alignment and link of an image, and the captions of other blocks;
- a table without a header row (its first row becomes the header);
- a table's header column, column widths, and bold rows and columns;
- blocks indented under a paragraph or heading, blocks inside a quote or callout, and blocks other
  than text, to-dos and list items inside a table cell (their text stays, in another place).

When a page written in this run lost something, one `note:` line on standard error says what and
in how many pages. With `--json` the same is under `losses`: `total` has the counts by kind, and
`files` lists each file that lost something, as `path` and `counts`. Both are empty when nothing
was lost. Pages that did not change are not counted; export into a new folder to count them all.

A mention of a page is written `@[Name](VIEW_ID)`, with the page's name and its view id. When that page gets another
name, the page with the mention is written again.

Example:

```bash
appf export General -o ./general-backup
# warning: skipped non-document view 'Tasks' (layout 1)
# note: Markdown cannot hold everything, so an import of this export will not bring back:
#   3 callouts (in 2 of 12 pages written). Keep the originals in AppFlowy if you need them as
#   they are.
# Wrote 12 pages to ./general-backup (1 skipped, 0 failed)

appf --json export General -o ./new-folder | jq '.losses'
# {
#   "files": [
#     { "counts": { "callout": 2 }, "path": "./new-folder/General/Plan.md" },
#     { "counts": { "callout": 1 }, "path": "./new-folder/General/Ideas.md" }
#   ],
#   "total": { "callout": 3 }
# }
```

## export --format pdf

Usage: `appf export <PATH> --format pdf -o <DEST> [--no-linked-pages] [--page-size a4|a3|letter|legal] [--landscape]`

Writes one PDF of a page or a database view, as Share > Export as > Export to PDF of the web app.
The server makes the PDF. DEST is a file (`.pdf` is added when it has another ending) or a folder,
where the file takes the page's name; a DEST that ends with `/` is a folder, made when it is
missing. An existing file is never overwritten: a ` (2)` name is used.

- A page: the PDF holds the pages its text links to, as the switch Include linked pages does when
  it is on. `--no-linked-pages` leaves them out.
- A database view: `--page-size` picks the paper (A4 by default) and `--landscape` lays it on its
  side. A wide table goes on to more pages. A database page in the sidebar gives the PDF of its first
  tab, the one the web app shows when you open it.

```bash
appf export "General/Meeting notes" --format pdf -o ./notes.pdf
appf export General/To-dos --format pdf -o . --page-size letter --landscape
```

## import

Usage: `appf import <PATH> <LOCAL> [--no-assets] [--title T] [--from notion|confluence]`

Makes pages under PATH from local Markdown, a grid from a CSV file, a page from an HTML, Word or
PDF file, or pages from a Notion or Confluence export.

- LOCAL is a folder: the folder becomes a page, each `.md` file a page under it, each sub-folder
  a page with its own pages. The text of `README.md` or `index.md` goes into the folder's page.
  Folders without Markdown (an `img` folder, for example) make no page. Under each folder page,
  the file pages come first, in file name order, then the sub-folder pages, in folder name order.
- LOCAL is one file: one page. `--title` names it; by default the file name is used. With a folder, `--title` is refused.
- A `.txt` file is read as Markdown too, as the web app's Import > Text & Markdown does. In a folder,
  only `.md` and `.markdown` files are imported.

Local images are uploaded to file storage and their links point to the uploaded files.
Web images keep their links. A missing image is a warning. `--no-assets` uploads nothing and
keeps the image links as written.

Only images inside the folder you import are uploaded (for one file: the folder of that file). An
image link that leads outside it, by an absolute path, by `..` or through a symbolic link, is a
warning and nothing is uploaded. Symbolic links to Markdown files and to folders are skipped with
a warning, and a single Markdown file that is a symbolic link is refused.

Each file is opened first and checked after that, so the file that was checked is the file that
is read. On Linux and macOS a Markdown file or an image with more than one hard link is not
read: it may be a second name of a file kept outside the folder. A Markdown file like that is
skipped with a warning (one single file: refused), an image is reported as an error and not
uploaded. To import such a file, make a plain copy of it first (`cp linked.md copy.md`).
Windows and other systems that are not Unix have no hard-link check: import only a folder whose
files are your own. Each import there says so once, in its warnings: `this system has no check
for files with a second name (hard link); import only a folder whose files are your own`.

```bash
appf import General/Notes ./notes
# warning: Skipped Markdown file, not imported: ./notes/linked.md (it has more than one hard link, ...)
```

Mentions, dates, reminders and inline formulas are read as `doc append` reads them (see
`crates/appf-doc/COMMANDS.md`): a page named by its path is looked up, a member by email, name or
id. A mention that cannot be found (a page that is not there, a person who is not a member of the
workspace) is not written as a mention: it stays in the page as plain text, `@` and the page path
or the name, and a warning names the file and the reason. A page that the same import makes
cannot be mentioned by its path, as it does not exist yet when the mention is looked up. When a
mentioned member is someone else, `appf` tells the server, as `doc append` does; when that fails,
the page is imported all the same, with a warning.

PATH must be a space or a page, not the workspace root.

### A CSV file

LOCAL is a file ending in `.csv`: the server makes a new grid from it, last under PATH, as the web
app's Import > CSV does. `--title` names it; by default the file name is used. The first line names
the fields, the first column becomes the primary field, and the server picks each field's type from
the values: Number, Checkbox (`true`, `false`, `yes`, `no`), Date, URL, else Text. Quotes, commas
in quotes and line breaks in quotes follow the usual CSV rules; every line must have as many values as
the first. `appf` uploads the file, waits for the server to finish (at most 10 minutes) and prints the
view id of the new page with the number of rows. A CSV file inside an imported folder is not
imported.

Now and then the server's worker gives up an import because the workspace changed while it worked
(`Workspace changed during import; retry the import to include the latest pages`), for example when
pages are made at the same moment. It then deletes the database it had begun and adds nothing to the
sidebar. When the server's answer says to retry, names no database or view, and no new page appeared
under PATH, `appf` says so on stderr and starts the import again, at most 3 tries in all, waiting a
second longer each time. If a page did appear under PATH since the first try began, also one that
appears during the wait before a new try, `appf` does not try again: the error lists that page and
gives the command to run once you have looked at it. After 3 failed tries the error
gives the same command to run later.

```bash
appf import General ./fruit.csv
# a0000009-0000-4000-8000-000000000009  fruit
# 1 database imported, 3 rows
```

### An HTML, Word or PDF file

LOCAL is a file ending in `.html`, `.htm`, `.doc`, `.docx` or `.pdf`: the server makes one page from
it, last under PATH, as the web app's Import > HTML, Word and PDF do. `--title` names it; by default
the file name is used. The server's AppFlowy worker does the work; `appf` uploads the file, waits for
it (at most 10 minutes) and prints the view id of the new page. What the server could not take
(images inside a PDF, comments and footnotes of a Word file, pages of a PDF that are only pictures) is
printed as a warning. The web app reads an HTML file in the browser instead; the page comes out the
same for headings, text styles and lists.

```bash
appf import General ./plan.docx --title "Garden plan"
# 6d1b0f0e-0000-5000-8000-000000000001  Garden plan
# 1 page imported, 0 warnings
```

### A Notion or Confluence export

LOCAL is a `.zip` file and `--from` says what made it: `notion` for a Notion export (Markdown & CSV),
`confluence` for a Confluence space export (HTML or CSV). The server makes its pages under PATH,
keeping their names and the pages inside them, as the web app's Import > Notion and Confluence do.
`--title` and `--no-assets` are refused. `appf` uploads the file (in parts when it is large; at most
1 GB), waits for the server (at most 10 minutes), then prints the new pages under PATH and the
server's count of items imported, failed and skipped. The server can mark the import done a moment
before it fills in that count: `appf` then asks again for up to 15 seconds. If no count comes, it
prints the number of new pages and says that the server's report gave no count. When the import fails the server does not say
why to `appf`; its import report goes by email to the account, when the server can send mail.
An export import fails now and then for the same reason as a CSV import (see above): the server had
imported every item, then the workspace changed, and it deleted them again. When the server marks
the import failed after it had imported items, and no new page appeared under PATH, `appf` says so
on stderr and tries again, at most 3 tries in all; an export the server fails before it imports an
item is not tried again. If a page did appear under PATH, the error lists it and gives the command
to run once you have looked at it.

```bash
appf import General ./notion-export.zip --from notion
# 9f86f1a2-0000-4000-8000-000000000002  Trip plan
# Notion export imported: 3 of 3 items, 0 failed, 0 skipped
```

Example:

```bash
appf import General/Notes ./notes
# 4 pages imported, 1 images uploaded, 0 warnings, 0 errors
```
