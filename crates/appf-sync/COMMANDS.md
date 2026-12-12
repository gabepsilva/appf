# appf-sync commands

Markdown export and import. Both take `--json` for a JSON answer.

## export

Usage: `appf export [PATH] -o <DEST>`

Writes pages as Markdown files.

- No PATH: the whole workspace goes into the folder DEST.
- A space, or a page with children: that part goes into the folder DEST. A page with children
  becomes a folder, and its own text goes into `README.md` inside it.
- A page without children: one `.md` file. If DEST is a folder, the file goes inside it.
  `.md` is added to DEST when it has no `.md` or `.markdown` ending. An existing file is never
  overwritten: a ` (2)` name is used instead. The file is always a new file: appf does not write
  through a symbolic link that waits at that name, and it stops with an error instead.
- In a folder export, a page file or `.appflowy-export-manifest.json` that is a symbolic link is
  replaced by a plain file. The file the link pointed to is left as it was. A linked folder inside
  DEST is still followed, so export into a folder that only you can write to.

Inline formatting (bold, italic, code, links), tables, nested lists, to-dos and math come through.
Grids, boards, calendars and chats are skipped and reported. A page that cannot be fetched is
reported, and the rest of the export goes on. Up to 8 pages are fetched at once.

The DEST folder must be new or empty. The one exception: a folder that holds an earlier
export of the same workspace (its `.appflowy-export-manifest.json`). Then only pages that
changed since are written again.

The summary says how many pages were written, skipped and failed.

Example:

```bash
appf export General -o ./general-backup
# Wrote 12 pages to ./general-backup (1 skipped, 0 failed)
```

## import

Usage: `appf import <PATH> <LOCAL> [--no-assets] [--title T]`

Makes pages under PATH from local Markdown.

- LOCAL is a folder: the folder becomes a page, each `.md` file a page under it, each sub-folder
  a page with its own pages. The text of `README.md` or `index.md` goes into the folder's page.
  Folders without Markdown (an `img` folder, for example) make no page.
- LOCAL is one file: one page. `--title` names it; by default the file name is used.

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
On Windows the hard-link check is not made.

```bash
appf import General/Notes ./notes
# warning: Skipped Markdown file, not imported: ./notes/linked.md (it has more than one hard link, ...)
```

PATH must be a space or a page, not the workspace root.

Example:

```bash
appf import General/Notes ./notes
# 4 pages imported, 1 images uploaded, 0 warnings, 0 errors
```
