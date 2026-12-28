# Safety

## Deleting and sharing

- There is no command that empties the trash, or creates or deletes a workspace.
- `page trash` and `space delete` move a page or a space, with every page in it, to the trash.
  `page restore` brings it back. `page delete` works only on what is already in the trash.
- These need `--yes`:
  - **Deletes for good:** `page delete`, `file rm`, `note rm`, `groups delete`, `db field clear` (every
    cell of a field), and the `db` commands that delete a row, a comment on a row, a field, an option,
    a view, a board column or a template.
  - **Takes access away:** `page unpublish`, `page share rm`, `members rm`, `space group rm` and
    `space access ... private`.
  - **Gives full control of a space** to its members, to others or to a group.
  - **Moves a whole space to the trash:** `space delete`.
- `page publish`, `page share add`, `members invite` and `members link` show pages to other people and
  do not ask first.
- The `page` commands work on a space too. A PATH with one part, such as `General`, is a whole space
  with every page in it, so check the PATH first.

## Writing

- The `doc` commands do not change the text of a locked page. `page unlock` unlocks it.
- `db row add` and `db row upsert` refuse a select value the field does not have.
  `db field option add` adds it.
- `file rm` deletes nothing when the page does not hold the file, or when that cannot be checked.
- A write that would delete or overwrite a value stored in a form `appf` does not expect is refused.

## Files on your computer

- `file upload`, `save`, `doc image` and `doc video` read regular files only.
- `import` uploads only images inside the folder you import. It skips symbolic links, and files with
  more than one hard link (not checked on Windows).
- `export` writes only inside the destination folder, never through a symbolic link, and a folder
  export never writes into a folder that holds other files. A page it cannot write is reported.
- An export into the folder of an earlier export keeps a file that you edited by hand. When its page
  changed too, your text goes to `Page.md.local-copy` beside it, and a warning names both files.

## Your session and the server

- The password and the tokens are never printed. A `credentials.json` that is a symbolic link, or that
  other users can read or write, is not used (who can read it is not checked on Windows). See
  [Authentication](README.md#sign-in).
- On a terminal, control characters in text from the server are shown as `�`. `--json`, and `doc get`
  into a file or a pipe, keep the text as it is.
- A document or database that could exhaust memory or never finish is refused.
