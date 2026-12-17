# Safety

- There is no command that empties the trash, or creates or deletes a workspace.
- `space delete` moves a space and every page in it to the trash, as the web app's Delete does, and
  needs `--yes`. `page restore` brings it back. `space access ... private` takes the space away from
  the other members and needs `--yes`.
- `page unpublish`, `page share rm` and `members rm` take access away and need `--yes`. The commands
  that show a page to other people, `page publish`, `page share add`, `members invite` and
  `members link`, say so in their help.
- The `page` commands do not refuse a space. `page rename`, `page move`, `page trash` and
  `page delete` send the request for a space as they do for a page, and the server decides. A space
  holds every page in it, so check the PATH first: one part, such as `General`, is a whole space.
- `page delete` works only on what is already in the trash.
- The `doc` commands that change the text of a page refuse a locked page, as the web app does.
  `page unlock` unlocks it.
- `page delete`, `file rm`, `db row rm`, `db field rm` and `note rm` delete for good and need `--yes`.
  `db field clear` empties every cell of a field for good and needs `--yes` too.
  Without it, the `db` commands list what would go and end with an error.
- `file rm` refuses an id the page does not hold and deletes nothing. It also deletes nothing when the
  server does not list the files of the page.
- `file upload`, `save`, `doc image --file` and `doc video --file` read regular files only.
- `import` skips a symbolic link, and a Markdown file or image that has more than one hard link
  (Linux and macOS). Make a plain copy first. Windows has no hard-link check, and `import` says so.
- `export` never writes through a symbolic link: one page always makes a new file, and a folder
  export that writes a page whose file is a link replaces the link and leaves its target alone. A
  link that stands where a page folder belongs is refused: the pages below it are not written, and
  the export says so. The check is made right before each write, so only someone who can change the
  destination folder during the export could still get around it.
- `db row add` and `db row upsert` refuse a select value the field does not have, and write
  nothing. `db field option add` adds the option.
- A folder export never writes into a folder that holds other files. The export of one page into a
  folder adds one new file there.
- An export into the folder of an earlier export keeps a file that you edited by hand. When its page
  changed too, your text goes to `Page.md.local-copy` beside it, and a warning names both files.
- `export` never writes outside the destination folder, whatever names and ids the server sends.
  A page whose id is not a UUID is not fetched and is reported as failed.
- `import` uploads only images that sit inside the folder you import (for one file: the folder of
  that file). It skips symbolic links to Markdown files and to folders, with a warning.
- The password and the tokens are never printed. See "Sign in" in
  [README.md](README.md#sign-in) for where the session is kept and which server it is sent to.
- A `credentials.json` that is a symbolic link, or that other users can read or write, is not used.
  Windows has no check of who can read it, and `login` says so.
- On a terminal, control characters in text from the server are shown as `�`. `--json`, and `doc get`
  into a file or a pipe, keep the text as it is.
- A document or database that could exhaust memory or never finish is refused: an answer of more
  than 64 MB, values nested deeper than 128 levels, or more than 250 000 shared types.
- A write that would delete or overwrite a value stored in an unexpected form is refused, and nothing
  is written.
