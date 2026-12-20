# Images, videos, audio, PDFs and files

## Put one on a page

```bash
appf doc image "General/Notes" --file chart.png
appf doc video "General/Notes" --file demo.mp4 --name "Demo"
appf doc add "General/Notes" file --file report.pdf --name "Report"
appf doc add "General/Notes" pdf --file report.pdf
appf doc add "General/Notes" audio --file interview.mp3
appf doc add "General/Notes" gallery --file a.png --file b.png
```

Each uploads the file and adds the block in one step. `file` makes an attachment, a line with the
name, for any file. `pdf` shows the PDF in the page, and `audio` a player, as the web app's PDF Embed
and Audio items do; they take a .pdf and an audio file only. `--url URL` in place of `--file` links to a
file on the web and uploads nothing. `--index N` sets the place; without it the block goes last.
Without `--file` and `--url`, `doc add` with `image`, `video`, `audio`, `file` or `pdf` makes an empty
block, to pick a file in the app: for a template.
An image fills the width of the text; `--width PIXELS` sets another width, with `doc image` and with
`doc add PATH image`. For an image that is on the page already (one that `save`, `doc append` or
`import` made from `![](URL)` has no width), get its id from `doc blocks` and run
`appf doc image-width <PATH> <BLOCK_ID> 320`; `default` in place of the number takes the width away.
The block keeps its id, so do not remove and add the image again to resize it.
The same commands take `row:<ROW_ID>`.

A file for a media cell of a database row goes in with the row command, which uploads it and keeps its
name and kind: `appf db row set "QA/Bugs" <ROW_ID> --cell 'Screenshots=./crash.png'`. See
[database.md](database.md).

`appf file upload` only stores the file: nothing shows on the page. Use it when you need the URL and
no block, or for an image with a caption, which `doc image` cannot set:

1. `appf file upload chart.png --to "General/Notes"` and take the URL.
2. `appf doc append "General/Notes" '![The caption](<URL>)'`. With `![](<URL>)` the image
   has no caption, as a new image of the web app.
3. To place it, get its id from `doc blocks` and run `doc move-block`.

When `doc image`, `doc video` or `doc add` fails after the upload, the file is stored without a
block. `appf file ls <PATH>` shows it.

`--file` takes a regular file. Markdown with local images: `appf import`, see
[export-import.md](export-import.md).

## Download

```bash
appf file ls "General/Notes"                                   # the full file ids
appf file download "General/Notes" "abc123=." -o report.pdf
appf file download "<FILE_URL>" -o report.pdf
```

A stored file is found by its page and its file id. The id is not the name shown on the page, and
it ends with a bare dot, not with the file ending: `abc123=.` (`abc123=` finds it too). To
download a certain image or video of a page, take its URL from `appf doc get <PATH>`.

A file URL needs the session, so `appf file download` works where a plain web request fails.

A file id can start with `-` and needs no `--`. Put a space after `-o` and `-w`: `-o report.pdf`.

## Delete

`appf file rm <PATH> <FILE_ID> --yes` deletes the stored file for good, and every block
that shows it breaks. The same file uploaded twice to a page is stored once, so two blocks can share
it. Removing the block (`doc rm-block`) leaves the file in storage.

Deleting a page (`page delete`) can leave its files in storage too. When they must go, list them with
`appf file ls` and remove them before you delete the page.
