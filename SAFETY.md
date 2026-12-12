# Safety

- There is no command that empties the trash, creates or deletes a workspace, creates a space, or
  changes members or sharing.
- The `page` commands do not refuse a space. `page rename`, `page move`, `page trash` and
  `page delete` send the request for a space as they do for a page, and the server decides. A space
  holds every page in it, so check the PATH first: one part, such as `General`, is a whole space.
- `page delete` works only on what is already in the trash.
- `page delete`, `file rm`, `db row rm` and `db field rm` delete for good and need `--yes`.
  Without it, the `db` commands list what would go and end with an error.
- `file rm` refuses an id the page does not hold and deletes nothing.
- `file upload`, `save`, `doc image --file` and `doc video --file` read regular files only.
- `import` skips a symbolic link, and a Markdown file or image that has more than one hard link
  (Linux and macOS). Make a plain copy first.
- `export` never writes through a symbolic link: one page always makes a new file, and a folder
  export replaces a page file that is a link and leaves the link's target alone.
- `db row add` and `db row upsert` refuse a select value the field does not have, and write
  nothing. `db field option add` adds the option.
- `export` never writes into a folder that holds other files.
- `export` never writes outside the destination folder, whatever names and ids the server sends.
  A page whose id is not a UUID is not fetched and is reported as failed.
- `import` uploads only images that sit inside the folder you import (for one file: the folder of
  that file). It skips symbolic links to Markdown files and to folders, with a warning.
- The password and the tokens are never printed. See "Sign in" in
  [README.md](README.md#sign-in) for where the session is kept and which server it is sent to.
