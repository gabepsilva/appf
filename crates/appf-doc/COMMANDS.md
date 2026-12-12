# Document commands

PATH is `Space/Page/Sub` (names match without case) or an id. A bare id is
used as the document id with no folder lookup, so a database row's document
works too. Add `--json` before the command name for JSON output.

## doc get

Print a document. Markdown by default; `--format json` prints the server's
JSON form of the document (blocks, children map, text map).

    appf doc get <PATH> [--format markdown|json]

    appf doc get "General/Notes/Meeting"

## doc blocks

List the top-level blocks in order: index, block id, type, and a short text
preview. Use it to find a block id or a place for `--index`. It warns when a
child list names a block that does not exist.

    appf doc blocks <PATH>

    appf doc blocks "General/Notes/Meeting"

## doc append

Add Markdown at the end of a document. The text comes from `--file`,
`--content`, or standard input.

    appf doc append <PATH> [--file F | --content TEXT]

    echo "- one more point" | appf doc append "General/Notes/Meeting"

## save

Make a new page under PARENT_PATH with Markdown as its content, and print the
new page's view id.

    appf save <PARENT_PATH> <TITLE> [--file F | --content TEXT]

    appf save "General/Notes" "Summary" --file summary.md

## doc video

Put a video block into a document. `--url` links a video on the web.
`--file` uploads a local file into the document's file storage first.
`--index` sets the top-level position (0 is the top); the default is the end.

    appf doc video <PATH> (--url URL | --file LOCAL) [--name NAME] [--index N]

    appf doc video "General/Notes/Meeting" --file demo.mp4 --name "Demo"

## doc image

Put an image block into a document, from a link or an uploaded file.

    appf doc image <PATH> (--url URL | --file LOCAL) [--index N]

    appf doc image "General/Notes/Meeting" --url https://example.com/chart.png --index 0

## doc rm-block

Remove blocks by id. Each block leaves its parent's child list, and the block,
everything inside it, and their texts are deleted. If one id is unknown,
nothing is changed.

    appf doc rm-block <PATH> <BLOCK_ID>...

    appf doc rm-block "General/Notes/Meeting" 7eecf53097 MjMt60s-4r
