# appf file

Files live in file storage under a parent directory. The parent is the
view id of the page the file belongs to. A file is found by page plus file id.
Every command takes `--json` (before the command name) for raw JSON.

The server makes the id of a file. An id from `file upload`, from `--file` of the
`doc` commands or from an upload in the web app ends with a bare dot, for example
`abc123=.`: the file ending is not part of it. A file that another client stored
under an id of its own can have the file ending after the dot (`xyz789=.pdf`).
`file url`, `file download`, `file info` and `file rm` also take the id without
the dot and what follows it (`abc123=`): appf looks the file up among the files of the page.
When two files of the page match, appf stops and names both full ids; run the
command again with one of them.

A file id may start with `-`. Give it as it is, `--` is not needed:

    appf file info "General/Notes" -abc123=.

An option joined to its value (`-oout.pdf`, `-wOther`) cannot stand before the
file id or directly after a full file URL: appf would read it as the file id, so
it stops and says so. Write it with a space (`-o out.pdf`, `-w Other`) or put it
after the file id.

## file upload

`appf file upload <LOCAL_FILE> --to <PATH> [--content-type MIME]`

Uploads a local file. Under 5 MB it is one request; 5 MB and more use the
multipart upload. Prints the file id and the URL. LOCAL_FILE must be a regular
file: a folder, a named pipe or a device is refused. A symbolic link is followed.

    appf file upload report.pdf --to "General/Notes"

## file ls

`appf file ls <PATH>`

Lists the stored files of a page: full file id, type, size in bytes and last
change time. It asks the server for the file list of the whole workspace and
shows the files of this page.

    appf file ls "General/Notes"
    # FILE ID   TYPE             BYTES  MODIFIED
    # abc123=.  application/pdf  48213  2026-01-02T03:04:05Z

## file url

`appf file url <PATH> <FILE_ID>`

Prints the file's URL (the file id is percent-encoded).

    appf file url "General/Notes" abc123=.

## file download

`appf file download <PATH> <FILE_ID> -o <LOCAL_FILE> [--force]`
`appf file download <FILE_URL> -o <LOCAL_FILE> [--force]`

Saves the file. Refuses to overwrite an existing file unless `--force`.
With a full file URL the id is used as written.

    appf file download "General/Notes" abc123=. -o report.pdf
    appf file download "General/Notes" abc123= -o report.pdf

## file info

`appf file info <PATH> <FILE_ID>`

Shows type, size and last change time.

    appf file info "General/Notes" abc123=.

## file rm

`appf file rm <PATH> <FILE_ID> --yes`

Deletes the stored file for good. Refuses without `--yes`. appf first reads the
file list of the page: when the page holds no such file, it says so and deletes
nothing. (The server itself answers "ok" for a file that does not exist.)

    appf file rm "General/Notes" abc123=. --yes

## file usage

`appf file usage`

Shows the storage used by the workspace. On this server the accounting is
off and the number is always 0.

    appf file usage
