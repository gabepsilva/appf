# appf file

Files live in file storage under a parent directory. The parent is the
view id of the page the file belongs to. A file is found by page plus file id.
Every command takes `--json` (before the command name) for raw JSON.

## file upload

`appf file upload <LOCAL_FILE> --to <PATH> [--content-type MIME]`

Uploads a local file. Under 5 MB it is one request; 5 MB and more use the
multipart upload. Prints the file id and the URL.

    appf file upload report.pdf --to "General/Notes"

## file url

`appf file url <PATH> <FILE_ID>`

Prints the file's URL (the file id is percent-encoded).

    appf file url "General/Notes" abc123=.pdf

## file download

`appf file download <PATH> <FILE_ID> -o <LOCAL_FILE> [--force]`
`appf file download <FILE_URL> -o <LOCAL_FILE> [--force]`

Saves the file. Refuses to overwrite an existing file unless `--force`.

    appf file download "General/Notes" abc123=.pdf -o report.pdf

## file info

`appf file info <PATH> <FILE_ID>`

Shows type, size and last change time.

    appf file info "General/Notes" abc123=.pdf

## file rm

`appf file rm <PATH> <FILE_ID> --yes`

Deletes the stored file for good. Refuses without `--yes`. Deleting a file that is
already gone is not an error on the server.

    appf file rm "General/Notes" abc123=.pdf --yes

## file usage

`appf file usage`

Shows the storage used by the workspace. On this server the accounting is
off and the number is always 0.

    appf file usage
