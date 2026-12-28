"""The e2e test cases. Each one gets a new, empty page.

A case is a number, a title, a check and the expected result. The check describes what `appf`
does today: it passes while that stays true. PARTIAL and FAIL cases say in `gap` what is missing.
"""

import contextlib
import datetime
import functools
import http.server
import io
import json
import os
import threading
import time
import urllib.error
import urllib.request
import uuid
import zipfile

from client import Broken, GapClosed, Page, need

PASS, PARTIAL, FAIL = "Pass", "Partial", "Fail"
CASES = []

PHOTO = b"\x89PNG\r\n\x1a\n photo"
VIDEO = b"\x00\x00\x00\x18ftypmp42 video"
SOUND = b"ID3 sound"
PAPER = b"%PDF-1.4 paper"
ARCHIVE = b"PK\x05\x06" + bytes(18)
SITE = "https://example.com"
AZURE = "appflowy_them_color_tint9"
FORM_LAYOUT = 9


class Case:
    def __init__(self, number, title, check, expected, gap):
        self.id = f"TC-{number:03}"
        self.title = title
        self.check = check
        self.expected = expected
        self.gap = gap


def case(number, title, check, expected=PASS, gap=""):
    need(not CASES or CASES[-1].id < f"TC-{number:03}", f"case {number} is out of order")
    need(bool(gap) == (expected != PASS), f"case {number}: PARTIAL and FAIL need a gap, PASS has none")
    CASES.append(Case(number, title, check, expected, gap))


# Checks that take values and serve several cases.


def holds(block, text, data):
    need(text is None or block.text == text, f"expected the text {text!r}, found {block}")
    for key, value in data.items():
        need(block.data.get(key) == value, f"expected {key}={value!r}, found {block}")


def block_change(command, value, kind, **data):
    """Runs a command of `appf doc` on the one line of a new page, then checks the block."""
    def check(page):
        page.add("text", "one")
        page.appf.run("doc", command, page.id, "--", page.only_block().id, value)
        block = page.only_block()
        need(block.kind == kind, block)
        holds(block, "one", data)
    return check


def adds(*arguments, block, text=None, **data):
    def check(page):
        page.add(*arguments)
        holds(page.block(block), text, data)
    return check


def markdown(source, block, text=None, **data):
    def check(page):
        page.append(source)
        holds(page.block(block), text, data)
    return check


def keeps_mark(source, plain):
    def check(page):
        page.add("text", source)
        holds(page.only_block(), plain, {})
        need(source in page.markdown(), page.markdown())
    return check


def uploads(kind, files, block):
    def check(page):
        paths = [page.appf.file(name, content) for name, content in files]
        page.add(kind, *(part for path in paths for part in ("--file", path)))
        links = web_addresses(page.block(block).data)
        need(len(links) == len(files), f"expected {len(files)} links, found {links}")
        for link, (name, content) in zip(links, files):
            copy = page.appf.file(f"back-{name}", b"")
            page.appf.run("file", "download", link, "--output", copy, "--force")
            with open(copy, "rb") as file:
                need(file.read() == content, f"{name} came back with another content")
    return check


def web_addresses(data):
    """Every distinct http address inside the data of a block, in order."""
    if isinstance(data, str):
        return [data] if data.startswith("http") else []
    values = data.values() if isinstance(data, dict) else data if isinstance(data, list) else []
    return list(dict.fromkeys(link for value in values for link in web_addresses(value)))


def new_database(kind, block=None):
    def check(page):
        page.add(kind, "--name", "Name")
        page.appf.run("db", "fields", page.block(block or kind).data["view_id"])
    return check


def linked_database(kind):
    def check(page):
        page.add(f"linked-{kind}", "--db", page.sibling("Source", "grid"))
        need(page.block(kind).data.get("database_id"), "the block has no database id")
    return check


def refuses_kind(kind):
    def check(page):
        page.appf.refuses("doc", "add", page.id, kind, because="invalid value")
        need(all(block.text == "" for block in page.blocks()), "the refused command wrote something")
    return check


@functools.cache
def vocabulary(appf, *scope):
    return appf.vocabulary(*scope)


def has_no_command(*words, scope=()):
    def check(page):
        known = vocabulary(page.appf, *scope)
        need("add" in known and "help" in known, f"the help could not be read: {known}")
        found = known.intersection(words)
        if found:
            raise GapClosed(f"appf now has a command, option or kind named {found}")
    return check


# 1. The "/" menu.


def page_link(page):
    page.add("page-link", "--page", page.sibling("Target"))
    page.only_block()
    need("](" in page.markdown(), page.markdown())


def sub_page(page):
    page.add("sub-page", "Name")
    page.block("sub_page")
    need("Name" in page.appf.run("tree", page.id), "the new page is not in the tree")


def empty_table(page):
    page.add("table", "--rows", "3", "--cols", "4")
    kinds = [block.kind for block in page.blocks()]
    size = kinds.count("simple_table_row"), kinds.count("simple_table_cell")
    need(size == (3, 12), f"rows and cells: {size}")


def inline_item(text, shown, plain):
    """Adds a line that holds a mention, a date or a formula. `doc get` prints it back as it was
    written; the stored text holds one sign in its place."""
    def check(page):
        page.add("text", text)
        need(page.only_block().text == plain, page.blocks())
        need(shown in page.markdown(), page.markdown())
    return check


formula_inside_a_sentence = inline_item("x $a^2$ y", "x $a^2$ y", "x $ y")


def page_mention_inside_a_sentence(page):
    target = page.sibling("Target")
    inline_item(f"See @[Target]({target}) now", f"]({target}) now", "See @ now")(page)


def person_mention(page):
    email = page.appf.environment["APPFLOWY_EMAIL"]
    inline_item(f"Ask @[me](person:{email}) now", "](person:", "Ask @ now")(page)


def reminder(page):
    page.add("date", "Call ", "--date", "2030-12-24T09:00", "--reminder", "oneHourBefore")
    shown = page.markdown()
    need("](date:2030-12-24T09:00" in shown and "?reminder=oneHourBefore)" in shown, shown)


def colours(page, name):
    """How many coloured pieces of text an export of the page counts: Markdown cannot hold them."""
    target = os.path.join(page.appf.folder, f"{name}.md")
    answer = json.loads(page.appf.run("--json", "export", page.id, "-o", target))
    return answer["losses"]["total"].get("colour", 0)


def colours_text(command):
    def check(page):
        page.add("text", "a red word")
        need(colours(page, "before") == 0, "the text has a colour before the command")
        page.appf.run("doc", command, page.id, "--match", "red", "--", page.only_block().id, "rose")
        need(page.only_block().text == "a red word", page.blocks())
        need(colours(page, "after") == 1, "the export counts no colour")
    return check


def comment_on_a_word(page):
    page.add("text", "A plain word here.")
    block = page.only_block()
    page.appf.run("doc", "comment", "add", page.id, block.id, "Check this", "--on", "word")
    threads = json.loads(page.appf.run("--json", "doc", "comment", "list", page.id))["threads"]
    need(len(threads) == 1, f"expected one thread, found {threads}")
    need(threads[0]["quoted_text"] == "word", f"the comment is not on the word: {threads}")
    page.appf.run("doc", "comment", "delete", page.id, threads[0]["comment_id"])
    after = json.loads(page.appf.run("--json", "doc", "comment", "list", page.id, "--show", "all"))
    need(after["threads"] == [], f"the comment is still there: {after}")


NO_COMMAND = "appf has no command for this."
OWN_PARAGRAPH = "It goes into a paragraph of its own, not inside a sentence."

case(1, "appf adds an AI transcript block", has_no_command("ai", "transcript"), FAIL, NO_COMMAND)
case(2, "appf asks the AI a question from a page", has_no_command("ai", "ask"), FAIL, NO_COMMAND)
case(3, "appf lets the AI continue the text", has_no_command("ai", "continue"), FAIL, NO_COMMAND)
case(4, "appf adds a line of text", adds("text", "Hello", block="paragraph", text="Hello"))
case(5, "appf adds a heading 1", adds("heading1", "Title", block="heading", text="Title", level=1))
case(6, "appf adds a heading 2", adds("heading2", "Title", block="heading", text="Title", level=2))
case(7, "appf adds a heading 3", adds("heading3", "Title", block="heading", text="Title", level=3))
case(8, "appf adds a bulleted list item", adds("bulleted-list", "Item", block="bulleted_list", text="Item"))
case(9, "appf adds a numbered list item", adds("numbered-list", "Item", block="numbered_list", text="Item"))
case(10, "appf adds a ticked to-do", adds("todo", "Task", "--checked", block="todo_list", text="Task", checked=True))
case(11, "appf adds a divider", adds("divider", block="divider"))
case(12, "appf adds a quote", adds("quote", "Text", block="quote", text="Text"))
case(13, "appf adds a link to another page inside a sentence", page_link, PARTIAL, OWN_PARAGRAPH)
case(14, "appf adds a page inside the page", sub_page)
case(15, "appf adds an empty table of the chosen size", empty_table)
case(16, "appf adds a callout with a chosen icon", adds("callout", "Note", "--icon", "💡", block="callout", text="Note", icon="💡"))
case(17, "appf adds a toggle list", adds("toggle-list", "Title", block="toggle_list", text="Title"))
case(18, "appf adds a toggle heading 1", adds("toggle-heading1", "Title", block="toggle_list", text="Title", level=1))
case(19, "appf adds a toggle heading 2", adds("toggle-heading2", "Title", block="toggle_list", text="Title", level=2))
case(20, "appf adds a toggle heading 3", adds("toggle-heading3", "Title", block="toggle_list", text="Title", level=3))
case(21, "appf uploads an image and shows it in the page", uploads("image", [("photo.png", PHOTO)], "image"))
case(22, "appf adds a photo gallery with two images", uploads("gallery", [("one.png", PHOTO + b"1"), ("two.png", PHOTO + b"2")], "multi_image"))
case(23, "appf uploads a video and shows it in the page", uploads("video", [("clip.mp4", VIDEO)], "video"))
case(24, "appf adds an audio file that plays in the page", uploads("audio", [("sound.mp3", SOUND)], "audio"))
case(25, "appf adds a PDF that can be read in the page", uploads("pdf", [("paper.pdf", PAPER)], "pdf"))
case(26, "appf embeds a Google Drive file", refuses_kind("google-drive"), FAIL, NO_COMMAND)
case(27, "appf adds a web bookmark", adds("bookmark", "--url", SITE, block="link_preview", url=SITE))
case(28, "appf uploads a file and attaches it to the page", uploads("file", [("archive.zip", ARCHIVE)], "file"))
case(29, "appf adds a grid database to the page", new_database("grid"))
case(30, "appf shows an existing database as a grid", linked_database("grid"))
case(31, "appf adds a Kanban board to the page", new_database("board"))
case(32, "appf shows an existing database as a Kanban board", linked_database("board"))
case(33, "appf adds a calendar database to the page", new_database("calendar"))
case(34, "appf shows an existing database as a calendar", linked_database("calendar"))
case(35, "appf adds a timeline database to the page", new_database("timeline"))
case(36, "appf shows an existing database as a timeline", linked_database("timeline"))
case(37, "appf adds a dashboard database to the page", new_database("dashboard"))
case(38, "appf shows an existing database as a dashboard", linked_database("dashboard"))
case(39, "appf adds a list database to the page", new_database("list"))
case(40, "appf shows an existing database as a list", linked_database("list"))
case(41, "appf adds a gallery database to the page", new_database("gallery-database", block="gallery"))
case(42, "appf shows an existing database as a gallery", linked_database("gallery"))
case(43, "appf adds a feed database to the page", new_database("feed"))
case(44, "appf shows an existing database as a feed", linked_database("feed"))
case(45, "appf adds a chart database to the page", new_database("chart"))
case(46, "appf shows an existing database as a chart", linked_database("chart"))
case(47, "appf adds a table of contents", adds("outline", block="outline"))
case(48, "appf adds a block equation", adds("math", "E=mc^2", block="math_equation", formula="E=mc^2"))
case(49, "appf adds a code block with a language", adds("code", "let a = 1;", "--language", "rust", block="code", text="let a = 1;", language="rust"))


def mermaid_from_a_file(page):
    page.add("mermaid", "--file", page.appf.file("flow.mmd", "graph TD; A-->B"))
    holds(page.only_block(), "graph TD; A-->B", {"language": "mermaid"})


case(50, "appf adds a Mermaid diagram from a file", mermaid_from_a_file)
case(51, "appf adds a formula inside a sentence", formula_inside_a_sentence)
case(52, "appf adds an emoji to a text", adds("text", "Done 🎉", block="paragraph", text="Done 🎉"))


date_and_reminder_inside_a_sentence = inline_item(
    "Call @[then](date:2030-12-24T09:00?reminder=oneHourBefore) now",
    "?reminder=oneHourBefore) now",
    "Call @ now",
)


case(53, "appf adds a date and a reminder inside a sentence", date_and_reminder_inside_a_sentence)


# 2. Creating lines.


def line_break(page):
    page.append("one<br>two")
    need(page.only_block().text == "one\ntwo", page.blocks())


def empty_line(page):
    for text in ("one", "", "two"):
        page.add("text", text)
    need([block.text for block in page.blocks()] == ["one", "", "two"], page.blocks())


def six_headings(page):
    page.append("\n\n".join(f"{'#' * level} Title" for level in range(1, 7)))
    need([block.data.get("level") for block in page.blocks()] == [1, 2, 3, 4, 5, 6], page.blocks())


def list_from_five(page):
    page.append("5. Item")
    holds(page.only_block(), "Item", {"number": 5})
    need(page.only_block().kind == "numbered_list", page.blocks())


def dividers(page):
    page.append("---\n\na\n\n***")
    need([block.kind for block in page.blocks()] == ["divider", "paragraph", "divider"], page.blocks())


def underscore_divider(page):
    page.append("___")
    page.append("a\n___\nb")
    need([block.kind for block in page.blocks()] == ["divider", "paragraph", "divider", "paragraph"], page.blocks())


def nested_list(page):
    page.append("- one\n  - two")
    levels = [(block.kind, block.text, block.depth) for block in page.blocks()]
    need(levels == [("bulleted_list", "one", 0), ("bulleted_list", "two", 1)], levels)


def nested_paragraph(page):
    page.append("one\n\ntwo")
    one, two = page.blocks()
    page.appf.run("doc", "move-block", page.id, "--into", one.id, "--", two.id)
    need([(block.text, block.depth) for block in page.blocks()] == [("one", 0), ("two", 1)], page.blocks())


def whole_markdown(page):
    page.append("## H\n\n- a\n\n- [ ] t\n\n> q\n\n```rust\nx\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |")
    kinds = [block.kind for block in page.blocks() if block.depth == 0]
    need(kinds == ["heading", "bulleted_list", "todo_list", "quote", "code", "simple_table"], kinds)


def table_from_markdown(page):
    page.add("table", "--file", page.appf.file("table.md", "| a | b |\n| --- | --- |\n| 1 | 2 |\n"))
    need("| 1 | 2 |" in page.markdown(), page.markdown())


def web_address(page):
    page.add("embed", "--url", SITE)
    page.add("bookmark", "--url", SITE)
    page.add("text", f"[site]({SITE})")
    page.add("text", f"See @[site]({SITE})")
    need(page.markdown().count(SITE) >= 4 and len(page.blocks()) == 4, page.markdown())
    need(f"]({SITE})" in page.markdown().split("See @", 1)[-1], page.markdown())


def arrows(page):
    page.add("text", "a -> b => c -- d", "--smart-symbols")
    need(page.only_block().text == "a \u2192 b \u21d2 c \u2014 d", page.blocks())


case(54, "appf adds a new line", adds("text", "Line", block="paragraph", text="Line"))
case(55, "appf keeps a line break inside one paragraph", line_break)
case(56, "appf adds an empty line", empty_line)
case(57, "appf turns Markdown # marks into headings 1 to 6", six_headings)
case(58, "appf turns a Markdown dash into a bulleted list", markdown("- Item", "bulleted_list", "Item"))
case(59, "appf turns 1. into a numbered list", markdown("1. Item", "numbered_list", "Item"))
case(60, "appf starts a numbered list at 5", list_from_five)
case(61, "appf turns - [ ] into a to-do", markdown("- [ ] Task", "todo_list", "Task", checked=False))
case(62, "appf turns - [x] into a ticked to-do", markdown("- [x] Task", "todo_list", "Task", checked=True))
case(63, "appf turns a Markdown > into a quote", markdown("> Text", "quote", "Text"))
case(64, "appf makes a toggle list line", adds("toggle-list", "Title", block="toggle_list", text="Title"))
case(65, "appf makes a toggle heading line", adds("toggle-heading1", "Title", block="toggle_list", text="Title", level=1))
case(66, "appf turns three backticks into a code block and keeps the language", markdown("```rust\nlet a = 1;\n```", "code", "let a = 1;", language="rust"))
case(67, "appf turns --- into a divider", dividers)
case(68, "appf turns $$ into a block equation", markdown("$$a^2$$", "math_equation", formula="a^2"))
case(69, "appf keeps the levels of a nested list", nested_list)
case(70, "appf puts a paragraph inside another", nested_paragraph)
case(71, "appf turns -> into an arrow", arrows)
case(72, "appf converts a whole Markdown text", whole_markdown)
case(73, "appf makes a table from Markdown", table_from_markdown)
case(74, "appf makes an image from Markdown", markdown(f"![]({SITE}/a.png)", "image", url=f"{SITE}/a.png"))
case(75, "appf adds a web address as a link, a bookmark, an embed and a mention", web_address)


# 3. Text formatting.

case(76, "appf makes text bold", keeps_mark("**bold**", "bold"))
case(77, "appf makes text italic", keeps_mark("*italic*", "italic"))
case(78, "appf underlines text", keeps_mark("<u>under</u>", "under"))
case(79, "appf strikes text through", keeps_mark("~~gone~~", "gone"))
case(80, "appf marks text as code", keeps_mark("`code`", "code"))
case(81, "appf links text to a web address", keeps_mark(f"[site]({SITE})", "site"))
case(82, "appf puts a formula in the middle of a sentence", formula_inside_a_sentence)
case(83, "appf colours text", colours_text("text-color"))
case(84, "appf gives text a background colour", colours_text("text-background"))
case(85, "appf aligns a line to the centre or the right", block_change("align", "center", kind="paragraph", align="center"))
case(86, "appf adds a comment to a text", comment_on_a_word)
case(87, "appf lets the AI improve a text", has_no_command("ai", "improve"), FAIL, NO_COMMAND)


# 4. Mentions.

case(88, "appf mentions a person", person_mention)
case(89, "appf mentions a page inside a sentence", page_mention_inside_a_sentence)
case(90, "appf mentions a date inside a sentence", inline_item("On @[then](date:2030-12-24) we go", "](date:2030-12-24) we go", "On @ we go"))
case(91, "appf sets a reminder", reminder)


# 5. Working with a block.


def edit_text(page):
    page.add("heading1", "Old")
    page.appf.run("doc", "set-text", page.id, "--", page.only_block().id, "New text")
    block = page.only_block()
    need((block.kind, block.text) == ("heading", "New text"), block)


def tick(page):
    page.add("todo", "Task")
    page.appf.run("doc", "set-text", page.id, "--checked", "true", "--", page.only_block().id)
    holds(page.only_block(), "Task", {"checked": True})


def insert_at_the_top(page):
    page.add("text", "one")
    page.add("text", "Hi", "--index", "0")
    need([block.text for block in page.blocks()] == ["Hi", "one"], page.blocks())


def move(page):
    page.append("one\n\ntwo\n\nthree")
    one, two, _ = page.blocks()
    page.appf.run("doc", "move-block", page.id, "--after", two.id, "--", one.id)
    need([block.text for block in page.blocks()] == ["two", "one", "three"], page.blocks())


def duplicate(page):
    page.add("text", "one")
    page.appf.run("doc", "duplicate", page.id, "--", page.only_block().id)
    need([block.text for block in page.blocks()] == ["one", "one"], page.blocks())


def block_link(page):
    page.add("text", "one")
    block = page.only_block()
    link = page.appf.run("doc", "link", page.id, "--", block.id)
    need(link.startswith("http") and block.id in link and page.id in link, link)


def delete(page):
    page.append("one\n\ntwo")
    page.appf.run("doc", "rm-block", page.id, "--", page.blocks()[0].id)
    need(page.only_block().text == "two", page.blocks())


DOC = ("doc",)

case(92, "appf changes the text of a block", edit_text)
case(93, "appf ticks a to-do", tick)
case(94, "appf adds a block at a chosen place", insert_at_the_top)
case(95, "appf moves a block", move)
case(96, "appf deletes a block", delete)
case(97, "appf duplicates one block", duplicate)
case(98, "appf turns a block into another kind", block_change("turn-into", "heading1", kind="heading", level=1))
case(99, "appf gives a block a background colour", block_change("block-background", "azure", kind="paragraph", bgColor=AZURE))
case(100, "appf gives the link to one block", block_link)
case(101, "appf undoes the last change", has_no_command("undo", "redo"), FAIL, NO_COMMAND)


# 6. Only in the command line.


def columns(page):
    page.add("columns", "--text", "Left", "--text", "Right")
    blocks = page.blocks()
    need([block.kind for block in blocks].count("simple_column") == 2, blocks)
    need([block.text for block in blocks if block.text] == ["Left", "Right"], blocks)


def code_from_a_file(page):
    page.add("code", "--file", page.appf.file("main.rs", "fn main() {}"), "--language", "rust")
    holds(page.only_block(), "fn main() {}", {"language": "rust"})


def append_a_file(page):
    page.appf.run("doc", "append", page.id, "--file", page.appf.file("list.md", "- one\n- two\n"))
    need([block.text for block in page.blocks()] == ["one", "two"], page.blocks())


def import_a_folder(page):
    page.appf.file("notes/first.md", "# A\n")
    page.appf.file("notes/second.md", "# B\n")
    page.appf.run("import", page.id, "notes")
    tree = page.appf.run("tree", page.id)
    need("first" in tree and "second" in tree, tree)


def export_a_page(page):
    page.append("hello")
    target = os.path.join(page.appf.folder, "page.md")
    page.appf.run("export", page.id, "-o", target)
    with open(target, encoding="utf-8") as file:
        need("hello" in file.read(), "the exported file does not hold the text of the page")


def append_from_a_pipe(page):
    page.appf.run("doc", "append", page.id, stdin="from a pipe\n")
    need(page.only_block().text == "from a pipe", page.blocks())


def json_output(page):
    try:
        json.loads(page.appf.run("--json", "doc", "get", page.id))
    except ValueError as error:
        raise Broken(f"not JSON: {error}") from error


def text_with_a_dash(page):
    page.appf.run("doc", "append", page.id, "- Item")
    holds(page.only_block(), "Item", {})
    need(page.only_block().kind == "bulleted_list", page.blocks())


case(102, "appf puts text in columns side by side", columns)
case(103, "appf fills a code block from a file", code_from_a_file)
case(104, "appf writes a Markdown file into a page", append_a_file)
case(105, "appf imports a folder of Markdown files", import_a_folder)
case(106, "appf exports a page to a Markdown file", export_a_page)
case(107, "appf reads the text from another program", append_from_a_pipe)
case(108, "appf prints JSON for scripts", json_output)
case(109, "appf accepts a text that starts with a dash", text_with_a_dash)


def a_linked_view_is_named_after_its_database(page):
    grid = page.appf.create(page.id, "Alpha", "grid")
    page.add("linked-grid", "--db", first_tab(page.appf, grid))
    need("[View of Alpha](" in page.markdown(), page.markdown())
    same([view["name"] for view in json.loads(page.appf.run("--json", "ls", page.id))],
         ["Alpha", "View of Alpha"])


def the_pages_under_a_page_are_counted(page):
    for name in "One", "Two":
        page.appf.create(page.id, name)
    same(page_children_line(page), "2")


def an_image_takes_the_width_asked_for(page):
    photo = page.appf.file("tc114.png", PHOTO)
    other = page.sibling("Second image")
    page.appf.run("doc", "image", page.id, "--file", photo, "--width", "320")
    page.appf.run("doc", "add", other, "image", "--file", photo, "--width", "320")
    same(page.block("image").data.get("width"), 320)
    stored = page.appf.run("--json", "doc", "get", "--format", "json", other)
    need('\\"width\\":320' in stored, "the second image has no width of 320")


def the_first_row_of_a_table_is_a_header(page):
    page.add("table", "--file", page.appf.file("tc116.md", "| Name | Age |\n| --- | --- |\n| Ann | 30 |\n"))
    holds(page.block("simple_table"), None, {"enable_header_row": True})


def added_text_may_start_with_a_dash(page):
    page.add("paragraph", "- Item")
    page.add("math", "--formula", "-x^2")
    same([(block.kind, block.text) for block in page.blocks()][0], ("paragraph", "- Item"))
    holds(page.block("math_equation"), None, {"formula": "-x^2"})


def an_imported_folder_keeps_the_order_of_its_names(page):
    names = ["01-one", "02-two", "03-three", "04-four"]
    files = names + [f"{folder}/{name}" for folder in "ab" for name in "xyz"]
    for name in reversed(files):
        page.appf.file(f"tc118/{name}.md", "Text\n")
    for number in range(3):
        target = page.appf.create(page.id, f"Import {number}")
        page.appf.run("import", target, "tc118")
        shown = [line.split("]", 1)[1].split("(")[0].strip()
                 for line in page.appf.run("tree", target).splitlines()]
        same(shown[-13:], ["tc118", *names, "a", "x", "y", "z", "b", "x", "y", "z"])


def an_export_to_a_new_folder_goes_into_it(page):
    page.append("Hello")
    folder = os.path.join(page.appf.folder, "tc119-out")
    page.appf.run("export", page.id, "-o", folder + "/")
    same(os.listdir(folder), ["TC-119.md"])
    need(not os.path.exists(folder + ".md"), "a file beside the folder was written")


case(111, "appf names a linked view after its database, also by id", a_linked_view_is_named_after_its_database)
case(113, "appf shows how many pages are under a page", the_pages_under_a_page_are_counted)
case(114, "appf puts an image into a page at the width you ask for", an_image_takes_the_width_asked_for)
case(116, "appf makes the first row of a Markdown table a header row", the_first_row_of_a_table_is_a_header)
case(117, "appf accepts a text that starts with a dash in doc add", added_text_may_start_with_a_dash)
case(118, "appf import keeps the file name order of a folder and its sub-folders",
     an_imported_folder_keeps_the_order_of_its_names)
case(119, "appf export to -o out/ writes the page into a new folder out", an_export_to_a_new_folder_goes_into_it)


# Databases. The numbers are those of the list of test cases; the ones between have no case here.


class Shop:
    """A grid with a Price, a Due date, a Done checkbox and three rows."""

    ROWS = {
        "Apple": ("2", "2026-12-24", "true"),
        "Pear": ("10", "2026-12-20", "false"),
        "Plum": ("", "", "false"),
    }

    def __init__(self, page, name="Shop"):
        self.appf = page.appf
        self.id = page.sibling(name, "grid")
        for row in self.rows():
            self.run("row", "rm", self.id, row["id"], "--yes")
        for field, kind in ("Price", "number"), ("Due", "date"), ("Paid", "checkbox"):
            self.run("field", "add", self.id, field, "--type", kind)
        self.ids = {}
        for title, (price, due, paid) in self.ROWS.items():
            self.run("row", "add", self.id, "--cell", f"Name={title}", "--cell", f"Price={price}",
                     "--cell", f"Due={due}", "--cell", f"Paid={paid}")
        for row in self.rows():
            self.ids[row["cells"]["Name"]] = row["id"]

    def run(self, *arguments):
        return self.appf.run("db", *arguments)

    def rows(self, *arguments):
        return json.loads(self.appf.run("--json", "db", "rows", self.id, *arguments))

    def names(self, *arguments):
        return [row["cells"]["Name"] for row in self.rows(*arguments)]

    def values(self, field):
        return {row["cells"]["Name"]: row["cells"].get(field) for row in self.rows()}

    def add_field(self, name, kind, *settings):
        self.run("field", "add", self.id, name, "--type", kind, *settings)

    def shows(self, text):
        need(text in self.run("fields", self.id), self.run("fields", self.id))


def same(found, wanted):
    need(found == wanted, f"expected {wanted}, found {found}")


def first_tab(appf, database_page):
    """The id of the first view inside the page of a database, the tab the web app opens."""
    return json.loads(appf.run("--json", "ls", database_page))[0]["view_id"]


def with_a_formula(check):
    def on_page(page):
        shop = Shop(page)
        shop.add_field("Twice", "formula", "--formula", 'prop("Price") * 2')
        check(shop)
    return on_page


def a_formula_is_added(shop):
    shop.shows("Formula")
    shop.appf.refuses("db", "field", "add", shop.id, "Bad", "--type", "formula", "--formula",
                      'prop("Nothing")', because="There is no field")


def a_formula_shows_its_value(shop):
    same(shop.values("Twice")["Pear"], "20")


def a_formula_shows_its_expression(shop):
    shop.shows('prop("Price") * 2')


def a_formula_is_changed(shop):
    shop.run("field", "set", shop.id, "Twice", "--formula", 'prop("Price") + 1')
    same(shop.values("Twice")["Pear"], "11")


def a_formula_follows_its_cells(shop):
    shop.run("row", "set", shop.id, shop.ids["Pear"], "--cell", "Price=7")
    same(shop.values("Twice")["Pear"], "14")


def a_formula_follows_a_new_field_name(shop):
    shop.run("field", "rename", shop.id, "Price", "Cost")
    shop.shows('prop("Cost") * 2')
    same(shop.values("Twice")["Pear"], "20")


def a_formula_shows_time_ago(shop):
    shop.add_field("Ago", "formula", "--formula",
                   'format(dateBetween(parseDate("2026-12-26"), prop("Due"), "days")) + " days ago"')
    same(shop.values("Ago")["Apple"], "2 days ago")


def a_formula_is_deleted(shop):
    shop.run("field", "rm", shop.id, "Twice", "--yes")
    need("Twice" not in shop.run("fields", shop.id), "the field is still there")


def rows_are_filtered_and_sorted(page):
    shop = Shop(page)
    same(shop.names("--filter", "Price > 1", "--sort", "Price desc"), ["Pear", "Apple"])
    same(shop.names("--filter", "Price is empty"), ["Plum"])
    same(shop.names("--filter", "Due before 2026-12-22"), ["Pear"])
    same(shop.names("--filter", "Paid is checked", "--filter", "Price is empty", "--any"),
         ["Apple", "Plum"])
    same(shop.names("--search", "ear"), ["Pear"])


def a_view_keeps_its_filters_and_sorts(page):
    shop = Shop(page)
    shop.run("filter", "add", shop.id, "Price is not empty")
    shop.run("sort", "add", shop.id, "Price desc")
    same(shop.names("--as-view"), ["Pear", "Apple"])
    shop.run("filter", "rm", shop.id, "--all")
    shop.run("sort", "rm", shop.id, "--all")
    same(shop.names("--as-view"), ["Apple", "Pear", "Plum"])


def rows_are_linked_and_summed(page):
    shop, orders = Shop(page), Shop(page, "Orders")
    orders.add_field("Items", "relation", "--relation", shop.id)
    orders.add_field("Sum", "rollup", "--through", "Items", "--target", "Price", "--calculate", "sum")
    orders.run("row", "set", orders.id, orders.ids["Plum"], "--cell", "Items=Apple,Pear")
    same(orders.values("Sum")["Plum"], "12")
    need("Apple, Pear" in orders.run("rows", orders.id), orders.run("rows", orders.id))


def a_field_gets_another_type(page):
    shop = Shop(page)
    shop.run("field", "type", shop.id, "Price", "text")
    same(shop.values("Price")["Pear"], "10")
    shop.run("field", "type", shop.id, "Price", "select")
    same(shop.values("Price")["Pear"], "10")


def a_field_is_copied_and_hidden(page):
    shop = Shop(page)
    shop.run("field", "duplicate", shop.id, "Price", "--name", "Old price")
    same(shop.values("Old price")["Pear"], "10")
    shop.run("field", "hide", shop.id, "Price")
    need("Price" not in shop.rows("--as-view")[0]["cells"], "the hidden field still shows")
    shop.run("field", "show", shop.id, "Price")
    need("Price" in shop.rows("--as-view")[0]["cells"], "the field does not show again")


def a_question_is_required(page):
    shop = Shop(page)
    form = page.appf.server.database_view(page.id, first_tab(page.appf, shop.id), "Signup", FORM_LAYOUT)
    shop.run("form", "require", form, "Name", "Price")
    need(shop.run("form", "list", form).count("required") == 2, shop.run("form", "list", form))
    shop.run("form", "optional", form, "Price")
    need(shop.run("form", "list", form).count("required") == 1, shop.run("form", "list", form))


def comment_threads(page, *options):
    """The text, the state and the replies of each thread that `appf doc comment list` shows."""
    threads = json.loads(page.appf.run("--json", "doc", "comment", "list", page.id, *options))["threads"]
    return [(thread["content"], thread["is_resolved"], [reply["content"] for reply in thread["replies"]])
            for thread in threads]


def a_comment_on_a_word(page):
    page.add("text", "Please review this sentence")
    block = page.only_block().id
    made = json.loads(page.appf.run("--json", "doc", "comment", "add", page.id, block, "Looks good",
                                    "--on", "review"))
    return block, made["comment_id"]


def a_thread_is_answered_and_resolved(page):
    _, comment = a_comment_on_a_word(page)
    page.appf.run("doc", "comment", "reply", page.id, comment, "Thank you")
    same(comment_threads(page), [("Looks good", False, ["Thank you"])])
    page.appf.run("doc", "comment", "resolve", page.id, comment)
    same(page.appf.run("doc", "comment", "list", page.id), "(no comments)")
    same(comment_threads(page, "--show", "resolved"), [("Looks good", True, ["Thank you"])])
    page.appf.run("doc", "comment", "resolve", page.id, comment, "--reopen")
    same(comment_threads(page), [("Looks good", False, ["Thank you"])])


def a_new_text_keeps_the_comments(page):
    block, _ = a_comment_on_a_word(page)
    page.appf.refuses("doc", "set-text", page.id, "--", block, "New words", because="--replace-all")
    same(texts(page), ["Please review this sentence"])
    same(comment_threads(page), [("Looks good", False, [])])
    page.appf.run("doc", "set-text", page.id, "--replace-all", "--", block, "New words")
    same(texts(page), ["New words"])
    same(page.appf.run("doc", "comment", "list", page.id), "(no comments)")


case(120, "appf adds a formula field", with_a_formula(a_formula_is_added))
case(121, "appf shows the value of a formula field", with_a_formula(a_formula_shows_its_value))
case(122, "appf shows the expression of a formula field", with_a_formula(a_formula_shows_its_expression))
case(123, "appf changes the expression of a formula field", with_a_formula(a_formula_is_changed))
case(124, "appf changes a cell that a formula uses, and the formula follows",
     with_a_formula(a_formula_follows_its_cells))
case(125, "appf renames a field that a formula uses, and the formula still works",
     with_a_formula(a_formula_follows_a_new_field_name))
case(126, "appf shows a date as time ago through a formula", with_a_formula(a_formula_shows_time_ago))
case(127, "appf deletes a formula field", with_a_formula(a_formula_is_deleted))
case(128, "appf replies to a comment and resolves its thread", a_thread_is_answered_and_resolved)
case(129, "appf keeps the comments on a text unless asked to replace all", a_new_text_keeps_the_comments)
case(130, "appf filters, sorts and searches the rows of a database", rows_are_filtered_and_sorted)
case(131, "appf saves filters and sorts in a view", a_view_keeps_its_filters_and_sorts)
case(132, "appf links rows of two databases and adds up a linked field", rows_are_linked_and_summed)
case(133, "appf changes the type of a field and converts its cells", a_field_gets_another_type)
case(134, "appf copies a field, hides it and shows it again", a_field_is_copied_and_hidden)
case(135, "appf makes a question of a form required", a_question_is_required)


class Talk:
    """The row Pear of a Shop, and its comments. A comment keeps its time in whole seconds, and the
    web app puts the comments of one second in no fixed order, so each new one waits a second."""

    def __init__(self, page):
        self.shop = Shop(page)
        self.row = self.shop.ids["Pear"]

    def run(self, command, *arguments):
        return self.shop.run("row", "comment", command, self.shop.id, self.row, *arguments)

    def add(self, text):
        time.sleep(1)
        return json.loads(self.shop.appf.run("--json", "db", "row", "comment", "add", self.shop.id,
                                             self.row, text))["comment_id"]

    def reply(self, to, text):
        time.sleep(1)
        return json.loads(self.shop.appf.run("--json", "db", "row", "comment", "reply", self.shop.id,
                                             self.row, to, text))["comment_id"]

    def stored(self, show="all"):
        answer = self.shop.appf.run("--json", "db", "row", "comment", "list", self.shop.id, self.row,
                                    "--show", show)
        return json.loads(answer)["comments"]

    def ids(self, show="open"):
        return [comment["id"] for comment in self.stored(show)]

    def one(self, comment_id):
        return next(comment for comment in self.stored() if comment["id"] == comment_id)

    def refuses(self, command, *arguments, because):
        self.shop.appf.refuses("db", "row", "comment", command, self.shop.id, self.row, *arguments,
                               because=because)


def a_row_takes_a_comment(page):
    talk = Talk(page)
    first = talk.add("Seen on Windows too.")
    me = json.loads(talk.shop.appf.run("--json", "whoami"))
    comment = talk.one(first)
    same(comment["content"], "Seen on Windows too.")
    same(comment["author_id"], me["uuid"])
    same(comment["is_resolved"], False)
    shown = talk.run("list")
    need("Seen on Windows too." in shown and "open" in shown, shown)


def a_reply_goes_into_its_thread(page):
    talk = Talk(page)
    first, other = talk.add("first"), talk.add("second")
    answer = talk.reply(first, "an answer")
    again = talk.reply(answer, "to the answer")
    same(talk.ids(), [first, answer, again, other])
    same(talk.one(again)["parent_comment_id"], first)


def a_thread_is_resolved_and_reopened(page):
    talk = Talk(page)
    first = talk.add("done?")
    talk.reply(first, "yes")
    talk.run("resolve", first)
    same(talk.ids(), [])
    same(len(talk.ids("resolved")), 2)
    talk.refuses("reply", first, "more", because="is resolved")
    talk.run("resolve", first, "--reopen")
    same(len(talk.ids()), 2)


def a_reply_is_not_resolved_alone(page):
    talk = Talk(page)
    answer = talk.reply(talk.add("first"), "reply")
    talk.refuses("resolve", answer, because="is a reply")


def a_comment_is_edited(page):
    talk = Talk(page)
    first = talk.add("old text")
    time.sleep(1)
    talk.run("edit", first, "new text")
    same(talk.one(first)["content"], "new text")
    need("(edited)" in talk.run("list"), talk.run("list"))


def a_comment_gets_a_reaction(page):
    talk = Talk(page)
    first = talk.add("nice")
    talk.run("react", first, "👍")
    talk.run("react", first, "👍")
    me = json.loads(talk.shop.appf.run("--json", "whoami"))["uuid"]
    same(json.loads(talk.one(first)["reactions"]), {"👍": [me]})
    need("👍 1" in talk.run("list"), talk.run("list"))
    talk.run("react", first, "👍", "--remove")
    same(json.loads(talk.one(first)["reactions"]), {})


def a_thread_is_deleted_with_its_replies(page):
    talk = Talk(page)
    first, other = talk.add("goes"), talk.add("stays")
    talk.reply(first, "goes too")
    talk.refuses("delete", first, because="--yes")
    same(len(talk.ids()), 3)
    talk.run("delete", first, "--yes")
    same(talk.ids(), [other])


def a_comment_names_its_row(page):
    talk = Talk(page)
    other = Shop(page, "Other")
    talk.shop.appf.refuses("db", "row", "comment", "add", other.id, talk.row, "x",
                           because="belongs to database")
    talk.refuses("reply", "0f0e0d0c-0000-4000-8000-000000000009", "x", because="no comment")
    talk.refuses("add", " ", because="empty")


def a_mention_shows_the_name(page):
    talk = Talk(page)
    me = json.loads(talk.shop.appf.run("--json", "whoami"))
    talk.add(f"Ask @[{me['name']}]({me['uuid']}) please")
    shown = talk.run("list")
    need(f"Ask @{me['name']} please" in shown, shown)


case(140, "appf adds a comment to a row", a_row_takes_a_comment)
case(141, "appf replies to a comment of a row, in its thread", a_reply_goes_into_its_thread)
case(142, "appf resolves a thread of a row and opens it again", a_thread_is_resolved_and_reopened)
case(143, "appf resolves a whole thread, not a reply", a_reply_is_not_resolved_alone)
case(144, "appf edits a comment of a row", a_comment_is_edited)
case(145, "appf adds a reaction to a comment of a row and takes it off", a_comment_gets_a_reaction)
case(146, "appf deletes a thread of a row with its replies, after --yes",
     a_thread_is_deleted_with_its_replies)
case(147, "appf refuses a comment on a row of another database, an unknown id and an empty text",
     a_comment_names_its_row)
case(148, "appf shows a mention in a comment of a row as the name", a_mention_shows_the_name)


# How a page looks: its icon and cover, and the Favorites of the sidebar.

CHIP = "artificial_intelligence/ai-chip-spark"
GREEN = "0xFF2AC985"


def look(page, view=None):
    return json.loads(page.appf.run("--json", "page", "info", view or page.id))


def icon(page, view=None):
    found = look(page, view).get("icon") or {}
    return found.get("ty"), found.get("value", "")


def cover(page, view=None):
    extra = look(page, view).get("extra") or {}
    found = extra.get("cover") or {}
    return found.get("type"), found.get("value")


def comes_back(page, link, content):
    copy = page.appf.file("back.png", b"")
    page.appf.run("file", "download", link, "--output", copy, "--force")
    with open(copy, "rb") as file:
        need(file.read() == content, "the image came back with another content")


def an_emoji_icon(page):
    page.appf.run("page", "icon", page.id, "🚀")
    same(icon(page), (0, "🚀"))
    need("icon:        emoji 🚀" in page.appf.run("page", "info", page.id), "page info hides the icon")
    page.appf.run("page", "icon", page.id, "--remove")
    same(icon(page)[1], "")
    need("icon:        -" in page.appf.run("page", "info", page.id), "page info still shows an icon")


def an_icon_of_the_icon_tab(page):
    page.appf.run("page", "icon", page.id, "--icon", CHIP, "--color", "green")
    kind, value = icon(page)
    same(kind, 2)
    same(json.loads(value), {"color": GREEN, "groupName": "artificial_intelligence",
                             "iconName": "ai-chip-spark"})
    need(f"icon {CHIP} green" in page.appf.run("page", "info", page.id), "page info hides the icon")


def an_image_icon(page):
    page.appf.run("page", "icon", page.id, "--file", page.appf.file("icon.png", PHOTO))
    kind, link = icon(page)
    same(kind, 1)
    comes_back(page, link, PHOTO)
    page.appf.run("page", "icon", page.id, "--url", f"{SITE}/icon.png")
    same(icon(page), (1, f"{SITE}/icon.png"))


def colour_covers(page):
    page.appf.run("page", "cover", page.id, "blue")
    same(cover(page), ("color", "appflowy_them_color_tint9"))
    need("cover:       colour blue" in page.appf.run("page", "info", page.id), "page info hides the cover")
    page.appf.run("page", "cover", page.id, "gradient3")
    same(cover(page), ("gradient", "appflowy_them_color_gradient3"))
    page.appf.run("page", "cover", page.id, "--remove")
    same(cover(page), (None, None))


def image_covers(page):
    page.appf.run("page", "cover", page.id, "--file", page.appf.file("cover.png", PHOTO))
    kind, link = cover(page)
    same(kind, "custom")
    comes_back(page, link, PHOTO)
    page.appf.run("page", "cover", page.id, "--url", f"{SITE}/cover.png")
    same(cover(page), ("custom", f"{SITE}/cover.png"))


def favorites(page):
    return json.loads(page.appf.run("--json", "page", "favorites"))


def favorite_ids(page):
    return [view["view_id"] for view in favorites(page)]


def favorites_newest_first(page):
    older = page.sibling("Older")
    page.appf.run("page", "favorite", older)
    time.sleep(1.1)
    page.appf.run("page", "favorite", page.id)
    need(look(page)["is_favorite"], "the page is not a favorite")
    found = favorite_ids(page)
    need(found.index(page.id) < found.index(older), f"not newest first: {found}")
    page.appf.run("page", "unfavorite", page.id)
    page.appf.run("page", "unfavorite", older)
    need(page.id not in favorite_ids(page), "the page is still a favorite")
    need("favorite:    no" in page.appf.run("page", "info", page.id), "page info still says favorite")


def a_favorite_under_more(page):
    pinned = page.sibling("Pinned")
    page.appf.run("page", "favorite", pinned)
    page.appf.run("page", "favorite", page.id, "--unpinned")
    found = {view["view_id"]: view["is_pinned"] for view in favorites(page)}
    same((found[pinned], found[page.id]), (True, False))
    ids = favorite_ids(page)
    need(ids.index(pinned) < ids.index(page.id), f"the pinned one is not first: {ids}")
    need("more" in page.appf.run("page", "favorites"), page.appf.run("page", "favorites"))
    for view in (pinned, page.id):
        page.appf.run("page", "unfavorite", view)


def a_cover_keeps_the_pin(page):
    page.appf.run("page", "favorite", page.id)
    page.appf.run("page", "cover", page.id, "green")
    page.appf.run("page", "cover", page.id, "--remove")
    found = {view["view_id"]: view["is_pinned"] for view in favorites(page)}
    same(found.get(page.id), True)
    page.appf.run("page", "unfavorite", page.id)


def wrong_looks_are_refused(page):
    page.appf.refuses("page", "icon", page.id, "hello", because="is not an emoji")
    page.appf.refuses("page", "icon", page.id, "--icon", "chip", because="is not an icon name")
    page.appf.refuses("page", "cover", page.id, "teal", because="is not a cover colour")
    page.appf.refuses("page", "cover", page.id, "--file", page.appf.file("paper.pdf", PAPER),
                      because="is not an image")
    same(icon(page), (None, ""))
    same(cover(page), (None, None))


def a_new_name_keeps_the_icon(page):
    page.appf.run("page", "icon", page.id, "🚀")
    page.appf.run("page", "rename", page.id, "Renamed")
    same(icon(page), (0, "🚀"))


case(150, "appf sets an emoji as the icon of a page and removes it", an_emoji_icon)
case(151, "appf sets an icon of the web app's Icon tab, in a colour", an_icon_of_the_icon_tab)
case(152, "appf sets an uploaded image and a linked image as the icon", an_image_icon)
case(153, "appf sets a colour cover and a gradient cover and removes the cover", colour_covers)
case(154, "appf sets an uploaded image and a linked image as the cover", image_covers)
case(155, "appf adds pages to the Favorites, lists them newest first and takes them out",
     favorites_newest_first)
case(156, "appf adds a favorite that is not pinned: the web app shows it under More",
     a_favorite_under_more)
case(157, "appf changes the cover of a favorite and the page stays pinned", a_cover_keeps_the_pin)
case(158, "appf refuses an icon that is not an emoji, a colour it does not know and a file that is "
     "not an image", wrong_looks_are_refused)
case(159, "appf renames a page and the page keeps its icon", a_new_name_keeps_the_icon)


def tabs(shop):
    """The views of the shop as (layout, name), in the order of the tabs."""
    answer = json.loads(shop.appf.run("--json", "db", "view", "list", shop.id))
    return [(view["layout"], view["name"]) for view in answer["views"]]


def tab_ids(shop):
    answer = json.loads(shop.appf.run("--json", "db", "view", "list", shop.id))
    return {view["name"]: view["view_id"] for view in answer["views"]}


def add_view(shop, layout, *name):
    return shop.run("view", "add", shop.id, "--layout", layout, *(("--name", *name) if name else ()))


def a_new_database_has_one_tab(page):
    same(tabs(Shop(page)), [("grid", "Grid")])


def views_of_every_layout_are_added(page):
    shop = Shop(page)
    for layout in ("board", "calendar", "timeline", "chart", "list", "gallery", "feed"):
        add_view(shop, layout)
    add_view(shop, "grid", "Second grid")
    same(tabs(shop), [("grid", "Grid"), ("board", "Board"), ("calendar", "Calendar"), ("timeline", "Timeline"),
                      ("chart", "Chart"), ("list", "List"), ("gallery", "Gallery"), ("feed", "Feed"),
                      ("grid", "Second grid")])
    same(shop.names("--as-view"), ["Apple", "Pear", "Plum"])


def a_form_comes_with_its_responses(page):
    shop = Shop(page)
    form = add_view(shop, "form", "Signup")
    same(tabs(shop), [("grid", "Grid"), ("form", "Signup"), ("grid", "Responses")])
    need("Name" in shop.run("form", "list", form), shop.run("form", "list", form))


def a_dashboard_is_added(page):
    shop = Shop(page)
    add_view(shop, "dashboard")
    same(tabs(shop), [("grid", "Grid"), ("dashboard", "Dashboard")])


def a_view_is_renamed(page):
    shop = Shop(page)
    board = add_view(shop, "board")
    shop.run("view", "rename", board, "By paid")
    same(tabs(shop)[1], ("board", "By paid"))
    need("By paid" in shop.run("filter", "list", board), shop.run("filter", "list", board))


def a_view_is_copied_with_its_filters(page):
    shop = Shop(page)
    grid = tab_ids(shop)["Grid"]
    add_view(shop, "list")
    shop.run("filter", "add", grid, "Price > 1")
    shop.run("view", "duplicate", grid)
    same(tabs(shop), [("grid", "Grid (Copy)"), ("grid", "Grid"), ("list", "List")])
    copy = tab_ids(shop)["Grid (Copy)"]
    rows = json.loads(shop.appf.run("--json", "db", "rows", copy, "--as-view"))
    same(sorted(row["cells"]["Name"] for row in rows), ["Apple", "Pear"])


def views_change_places(page):
    shop = Shop(page)
    add_view(shop, "board")
    calendar = add_view(shop, "calendar")
    shop.run("view", "move", calendar, "--first")
    same([name for _, name in tabs(shop)], ["Calendar", "Grid", "Board"])
    shop.run("view", "move", calendar, "--after", tab_ids(shop)["Board"])
    same([name for _, name in tabs(shop)], ["Grid", "Board", "Calendar"])


def a_view_is_deleted_after_a_yes(page):
    shop = Shop(page)
    grid = tab_ids(shop)["Grid"]
    board = add_view(shop, "board")
    shop.appf.refuses("db", "view", "rm", board, because="Run it again with --yes")
    shop.run("view", "rm", board, "--yes")
    same(tabs(shop), [("grid", "Grid")])
    need(board in shop.appf.run("trash", "list"), "the view is not in the trash")
    shop.appf.refuses("db", "view", "rm", grid, "--yes", because="only view")
    same(shop.names(), ["Apple", "Pear", "Plum"])


def a_board_is_grouped_and_hides_groups(page):
    shop = Shop(page)
    board = add_view(shop, "board")
    shop.add_field("Kind", "select")
    shop.run("field", "option", "add", shop.id, "Kind", "Fruit", "Nut")
    shop.run("view", "group", board, "--by", "Paid")
    groups = json.loads(shop.appf.run("--json", "db", "view", "group", board))
    same([(g["name"], g["visible"]) for g in groups["groups"]], [("Checked", True), ("Unchecked", True)])
    shop.run("view", "group", board, "--by", "Kind", "--hide", "No Kind", "--hide", "nut", "--hide-empty")
    groups = json.loads(shop.appf.run("--json", "db", "view", "group", board))
    same(groups["field"], "Kind")
    same(groups["hide_empty_groups"], True)
    same([(g["name"], g["visible"]) for g in groups["groups"]],
         [("No Kind", False), ("Fruit", True), ("Nut", False)])
    shop.appf.refuses("db", "view", "group", board, "--by", "Price", because="select, multi select or checkbox")


def a_calendar_and_a_timeline_use_a_date_field(page):
    shop = Shop(page)
    shop.add_field("Ends", "date")
    calendar, timeline = add_view(shop, "calendar"), add_view(shop, "timeline")
    shop.run("view", "dates", calendar, "--field", "Ends")
    same(json.loads(shop.appf.run("--json", "db", "view", "dates", calendar))["field"], "Ends")
    shop.run("view", "dates", timeline, "--field", "Due", "--end", "Ends")
    dates = json.loads(shop.appf.run("--json", "db", "view", "dates", timeline))
    same((dates["field"], dates["end_field"]), ("Due", "Ends"))
    shop.run("view", "dates", timeline, "--no-end")
    same(json.loads(shop.appf.run("--json", "db", "view", "dates", timeline))["end_field"], None)
    shop.appf.refuses("db", "view", "dates", calendar, "--field", "Price", because="is not a date")


case(160, "appf lists the views of a database as its tabs", a_new_database_has_one_tab)
case(161, "appf adds views of every layout to a database, as the \"+\" of the tabs does",
     views_of_every_layout_are_added)
case(162, "appf adds a form view, with its Responses grid", a_form_comes_with_its_responses)
case(163, "appf adds a dashboard view", a_dashboard_is_added)
case(164, "appf renames a view", a_view_is_renamed)
case(165, "appf copies a view with its filters, before it as the web app does", a_view_is_copied_with_its_filters)
case(166, "appf moves the tab of a view", views_change_places)
case(167, "appf deletes a view only with --yes, and never the last one", a_view_is_deleted_after_a_yes)
case(168, "appf groups a board by a field and hides groups", a_board_is_grouped_and_hides_groups)
case(169, "appf picks the date fields of a calendar and a timeline", a_calendar_and_a_timeline_use_a_date_field)


def view_json(shop, *arguments):
    return json.loads(shop.appf.run("--json", "db", "view", *arguments))


def field_names(shop):
    return [field["name"] for field in json.loads(shop.appf.run("--json", "db", "fields", shop.id))]


def a_grid_becomes_a_board_grouped_by_its_first_select(page):
    shop = Shop(page)
    grid = tab_ids(shop)["Grid"]
    shop.run("view", "layout", grid, "board")
    same(tabs(shop), [("board", "Grid")])
    same(view_json(shop, "group", grid)["field"], "Type")
    shop.run("view", "layout", grid, "grid")
    same(tabs(shop), [("grid", "Grid")])
    same(shop.names("--as-view"), ["Apple", "Pear", "Plum"])


def a_view_becomes_a_calendar_a_timeline_and_a_list(page):
    shop = Shop(page)
    grid = tab_ids(shop)["Grid"]
    shop.run("filter", "add", grid, "Price > 1")
    shop.run("view", "layout", grid, "calendar")
    same(view_json(shop, "dates", grid)["field"], "Due")
    shop.run("view", "layout", grid, "timeline")
    same(view_json(shop, "timeline", grid)["zoom"], "month")
    shop.run("view", "layout", grid, "list")
    same(tabs(shop), [("list", "Grid")])
    same(sorted(row["cells"]["Name"] for row in shop.rows("--as-view")), ["Apple", "Pear"])
    same(field_names(shop).count("Date"), 0)
    shop.appf.refuses("db", "view", "layout", grid, "form", because="appf db view add --layout form")


def a_calendar_without_a_date_field_gets_one(page):
    plain = page.sibling("Plain", "grid")
    grid = json.loads(page.appf.run("--json", "db", "view", "list", plain))["views"][0]["view_id"]
    page.appf.run("db", "view", "layout", grid, "calendar")
    fields = [field["name"] for field in json.loads(page.appf.run("--json", "db", "fields", plain))]
    same(fields.count("Date"), 1)
    same(json.loads(page.appf.run("--json", "db", "view", "calendar", grid))["field"], "Date")


def a_board_colours_its_columns_and_calculates(page):
    shop = Shop(page)
    board = add_view(shop, "board")
    shop.run("field", "option", "add", shop.id, "Type", "Fruit", "Nut")
    shop.run("view", "group", board, "--by", "Type", "--hide", "Nut", "--color-columns", "--color", "Fruit=green",
             "--expand-hidden", "--calculate", "sum", "--of", "Price")
    board_view = view_json(shop, "group", board)
    same((board_view["color_columns"], board_view["collapse_hidden_groups"]), (True, False))
    same(board_view["calculation"], {"calculate": "sum", "of": "Price"})
    same([(g["name"], g["color"]) for g in board_view["groups"]][1], ("Fruit", "green"))
    shop.run("view", "group", board, "--no-color-columns", "--collapse-hidden", "--calculate", "count")
    board_view = view_json(shop, "group", board)
    same((board_view["color_columns"], board_view["collapse_hidden_groups"]), (False, True))
    same(board_view["calculation"], {"calculate": "count", "of": None})


def a_board_refuses_what_its_menus_do_not_offer(page):
    shop = Shop(page)
    board = add_view(shop, "board")
    shop.run("view", "group", board, "--by", "Type")
    shop.appf.refuses("db", "view", "group", board, "--calculate", "sum", "--of", "Name", because="It can: count-unique")
    shop.appf.refuses("db", "view", "group", board, "--color", "No Type=green", because="no option to colour")
    shop.appf.refuses("db", "view", "group", board, "--color", "No Type=charcoal", because="Unknown colour")


def a_calendar_shows_some_days_from_monday(page):
    shop = Shop(page)
    calendar = add_view(shop, "calendar")
    shop.run("view", "calendar", calendar, "--week-starts", "monday", "--show", "3")
    same(view_json(shop, "calendar", calendar)["shows"], "3 days")
    same(view_json(shop, "calendar", calendar)["week_starts"], "monday")
    shop.run("view", "calendar", calendar, "--show", "month")
    same(view_json(shop, "calendar", calendar)["shows"], "month")


def a_timeline_takes_its_settings(page):
    shop = Shop(page)
    timeline = add_view(shop, "timeline")
    shop.add_field("After", "relation", "--relation", shop.id)
    shop.run("view", "timeline", timeline, "--zoom", "bi-week", "--week-starts", "monday", "--hide-table",
             "--table-field", "Price", "--progress", "Price", "--dependencies", "After", "--field-lists", "blocking",
             "--shift", "keep-gap", "--avoid-weekends")
    settings = view_json(shop, "timeline", timeline)
    same({key: settings[key] for key in ("zoom", "week_starts", "show_table", "table_fields", "progress_field",
                                         "dependency_field", "field_lists", "shift", "avoid_weekends")},
         {"zoom": "bi-week", "week_starts": "monday", "show_table": False, "table_fields": ["Price"],
          "progress_field": "Price", "dependency_field": "After", "field_lists": "blocking", "shift": "keep-gap",
          "avoid_weekends": True})
    shop.run("view", "timeline", timeline, "--no-progress", "--no-dependencies", "--no-table-fields")
    settings = view_json(shop, "timeline", timeline)
    same((settings["progress_field"], settings["dependency_field"], settings["table_fields"]), (None, None, []))


def a_timeline_refuses_fields_of_the_wrong_kind(page):
    shop = Shop(page)
    timeline = add_view(shop, "timeline")
    shop.appf.refuses("db", "view", "timeline", timeline, "--progress", "Due", because="is not a number field")
    shop.appf.refuses("db", "view", "timeline", timeline, "--dependencies", "Price", because="relation field")
    shop.appf.refuses("db", "view", "calendar", timeline, "--show", "week", because="is not a calendar")


case(170, "appf turns a grid into a board grouped by its first select, and back", a_grid_becomes_a_board_grouped_by_its_first_select)
case(171, "appf turns a view into a calendar, a timeline and a list; filters stay", a_view_becomes_a_calendar_a_timeline_and_a_list)
case(172, "appf adds a Date field for a calendar when there is none, as the web app does", a_calendar_without_a_date_field_gets_one)
case(173, "appf colours the columns of a board, folds the hidden groups and sets the column calculation", a_board_colours_its_columns_and_calculates)
case(174, "appf refuses a column calculation or colour the board menu does not offer", a_board_refuses_what_its_menus_do_not_offer)
case(175, "appf sets the first day of the week and the days a calendar shows", a_calendar_shows_some_days_from_monday)
case(176, "appf sets the zoom, table, progress, dependencies and weekends of a timeline", a_timeline_takes_its_settings)
case(177, "appf refuses timeline fields of the wrong kind", a_timeline_refuses_fields_of_the_wrong_kind)


# The tabs of a database inside a document are listed in its block, as the web app keeps them there.


def block_tabs(page, kind="grid"):
    return page.block(kind).data["view_ids"]


def listed_tabs(page, view):
    answer = json.loads(page.appf.run("--json", "db", "view", "list", view))
    return [view["view_id"] for view in answer["views"]]


def inline_grid(page):
    page.add("grid")
    return block_tabs(page)[0]


def a_tab_is_added_to_a_database_inside_a_page(page):
    grid = inline_grid(page)
    board = page.appf.run("db", "view", "add", grid, "--layout", "board")
    same(block_tabs(page), [grid, board])
    same(listed_tabs(page, grid), [grid, board])
    same(page.block("grid").data["view_id"], grid)


def a_tab_inside_a_page_is_copied_before_it(page):
    grid = inline_grid(page)
    board = page.appf.run("db", "view", "add", grid, "--layout", "board")
    copy = page.appf.run("db", "view", "duplicate", board)
    same(block_tabs(page), [grid, copy, board])


def a_tab_inside_a_page_changes_places(page):
    grid = inline_grid(page)
    board = page.appf.run("db", "view", "add", grid, "--layout", "board")
    calendar = page.appf.run("db", "view", "add", grid, "--layout", "calendar")
    page.appf.run("db", "view", "move", calendar, "--first")
    same(block_tabs(page), [calendar, grid, board])
    same(page.block("grid").data["view_id"], calendar)
    page.appf.run("db", "view", "move", calendar, "--after", board)
    same(block_tabs(page), [grid, board, calendar])


def a_tab_inside_a_page_is_deleted(page):
    grid = inline_grid(page)
    board = page.appf.run("db", "view", "add", grid, "--layout", "board")
    page.appf.run("db", "view", "rm", board, "--yes")
    same(block_tabs(page), [grid])
    need(board in page.appf.run("trash", "list"), "the view is not in the trash")
    page.appf.refuses("db", "view", "rm", grid, "--yes", because="only view")


def a_linked_view_inside_a_page_has_its_own_tabs(page):
    grid = inline_grid(page)
    page.add("linked-board", "--db", grid)
    linked = block_tabs(page, "board")[0]
    calendar = page.appf.run("db", "view", "add", linked, "--layout", "calendar")
    same(block_tabs(page, "board"), [linked, calendar])
    same(block_tabs(page), [grid])
    parent = json.loads(page.appf.run("--json", "page", "info", calendar))["parent_view_id"]
    same(parent, page.id)


SPACE = "Shared"


def space_look(page):
    spaces = json.loads(page.appf.run("--json", "space", "list"))
    extra = next(space["extra"] for space in spaces if space["name"] == SPACE)
    return extra.get("space_icon"), extra.get("space_icon_color")


def with_the_space_put_back(check):
    @functools.wraps(check)
    def checked(page):
        try:
            check(page)
        finally:
            page.appf.run("space", "icon", SPACE, "interface_essential/home-3", "--color", "purple")
    return checked


@with_the_space_put_back
def a_space_gets_an_icon_and_a_colour(page):
    page.appf.run("space", "icon", SPACE, "map_travel/airplane", "--color", "orange")
    same(space_look(page), ("map_travel/airplane", "0xFFFF8933"))
    need("map_travel/airplane orange" in page.appf.run("space", "list"), page.appf.run("space", "list"))


@with_the_space_put_back
def a_space_changes_colour_and_loses_its_icon(page):
    page.appf.run("space", "icon", SPACE, "map_travel/airplane", "--color", "orange")
    page.appf.run("space", "color", SPACE, "blue")
    same(space_look(page), ("map_travel/airplane", "0xFF409BF8"))
    page.appf.run("space", "icon", SPACE, "--remove")
    same(space_look(page), ("", ""))


def icons_of_spaces_and_pages_do_not_mix(page):
    page.appf.refuses("page", "icon", SPACE, "🚀", because="is a space")
    page.appf.refuses("space", "icon", page.id, "map_travel/airplane", because="not a space")
    page.appf.refuses("space", "icon", SPACE, "airplane", because="not an icon name")


def a_space_is_renamed(page):
    try:
        page.appf.run("page", "rename", SPACE, "Team")
        spaces = json.loads(page.appf.run("--json", "space", "list"))
        need("Team" in [space["name"] for space in spaces], spaces)
    finally:
        page.appf.run("page", "rename", "Team", SPACE)


case(180, "appf adds a tab to a database inside a page, and its block lists it", a_tab_is_added_to_a_database_inside_a_page)
case(181, "appf copies a tab of a database inside a page, before it", a_tab_inside_a_page_is_copied_before_it)
case(182, "appf moves a tab of a database inside a page", a_tab_inside_a_page_changes_places)
case(183, "appf deletes a tab of a database inside a page, never the last one", a_tab_inside_a_page_is_deleted)
case(184, "appf adds a tab to a linked view inside a page, under that page", a_linked_view_inside_a_page_has_its_own_tabs)
case(185, "appf sets the icon of a space and its colour", a_space_gets_an_icon_and_a_colour)
case(186, "appf changes the colour of a space and removes its icon", a_space_changes_colour_and_loses_its_icon)
case(187, "appf keeps the icons of spaces and pages apart", icons_of_spaces_and_pages_do_not_mix)
case(188, "appf renames a space", a_space_is_renamed)


# Mentions and files in the comments of a row.


def mentions_by_name_and_email(page):
    talk = Talk(page)
    me = json.loads(talk.shop.appf.run("--json", "whoami"))
    talk.shop.appf.server.name_the_user("Ada Lovelace")
    try:
        first = talk.add("Ask @[Ada](person:Ada Lovelace) and @[x](person:tester@example.com).")
        same(talk.one(first)["content"],
             f"Ask @[Ada Lovelace]({me['uuid']}) and @[Ada Lovelace]({me['uuid']}).")
        shown = talk.run("list")
        need("Ask @Ada Lovelace and @Ada Lovelace." in shown, shown)
        time.sleep(1)
        talk.run("edit", first, "Now @[A](person:ada lovelace)")
        same(talk.one(first)["content"], f"Now @[Ada Lovelace]({me['uuid']})")
    finally:
        talk.shop.appf.server.name_the_user(me["name"])


def a_mention_of_a_stranger_is_refused(page):
    talk = Talk(page)
    talk.refuses("add", "Ask @[Bo](person:bo@example.com)", because="No member")
    same(talk.ids("all"), [])


def comment_files(talk, comment_id):
    return talk.one(comment_id)["attachments"]


def files_go_with_a_comment_and_a_reply(page):
    talk = Talk(page)
    photo, paper = talk.shop.appf.file("photo.png", PHOTO), talk.shop.appf.file("paper.pdf", PAPER)
    first = json.loads(talk.shop.appf.run("--json", "db", "row", "comment", "add", talk.shop.id,
                                          talk.row, "Two files", "--file", photo, "--file", paper))
    files = comment_files(talk, first["comment_id"])
    same([(f["name"], f["file_type"], f["size"]) for f in files],
         [("photo.png", "image/png", len(PHOTO)), ("paper.pdf", "application/pdf", len(PAPER))])
    view = json.loads(talk.shop.appf.run("--json", "db", "view", "list", talk.shop.id))["views"][0]
    for file in files:
        need(f"/v1/blob/{view['view_id']}/" in file["url"], file)
        need(file["uploaded_at"] > 10**12, f"not in milliseconds: {file}")
    time.sleep(1)
    reply = json.loads(talk.shop.appf.run("--json", "db", "row", "comment", "reply", talk.shop.id,
                                          talk.row, first["comment_id"], "--file", paper))
    same(talk.one(reply["comment_id"])["content"], "")
    shown = talk.run("list")
    need("Two files [file: photo.png] [file: paper.pdf]" in shown, shown)


def a_file_of_a_comment_is_shown_and_saved(page):
    talk = Talk(page)
    paper = talk.shop.appf.file("paper.pdf", PAPER)
    first = json.loads(talk.shop.appf.run("--json", "db", "row", "comment", "add", talk.shop.id,
                                          talk.row, "--file", paper))["comment_id"]
    links = talk.run("file", first)
    need("paper.pdf" in links and "/api/file_storage/" in links, links)
    saved = os.path.join(talk.shop.appf.folder, "saved.pdf")
    talk.run("file", first, "-o", saved)
    with open(saved, "rb") as file:
        same(file.read(), PAPER)


def a_file_is_saved_only_when_it_is_clear_which(page):
    talk = Talk(page)
    paper = talk.shop.appf.file("paper.pdf", PAPER)
    two = json.loads(talk.shop.appf.run("--json", "db", "row", "comment", "add", talk.shop.id,
                                        talk.row, "x", "--file", paper, "--file", paper))["comment_id"]
    talk.refuses("file", two, "-o", "out.pdf", because="Name the one")
    talk.refuses("file", two, "paper.pdf", "-o", "out.pdf", because="more than one")
    bare = talk.add("no file")
    talk.refuses("file", bare, because="has no file")
    kept = talk.shop.appf.file("kept.pdf", b"mine")
    file_id = comment_files(talk, two)[0]["id"]
    talk.refuses("file", two, file_id, "-o", kept, because="already exists")
    talk.refuses("add", "y", "--file", "missing.pdf", because="Cannot read")


case(190, "appf mentions a member in a comment of a row by name or email, as the web app's @ "
     "picker writes it", mentions_by_name_and_email)
case(191, "appf refuses a mention of someone who is not a member, and writes nothing",
     a_mention_of_a_stranger_is_refused)
case(192, "appf attaches files to a comment and a reply of a row, as the web app stores them",
     files_go_with_a_comment_and_a_reply)
case(193, "appf shows the links of the files of a comment and saves one",
     a_file_of_a_comment_is_shown_and_saved)
case(194, "appf saves a file of a comment only when it is clear which, and keeps a local file",
     a_file_is_saved_only_when_it_is_clear_which)


# Publish to the web, share a page with people, workspace members.


class Published:
    """What the server serves to anyone, without a session, for a published page."""

    def __init__(self, page):
        self.appf = page.appf

    def info(self, page_id):
        return json.loads(self.appf.run("--json", "page", "published", page_id))

    def public_text(self, info):
        """The stored copy of a published page, as the public web page reads it. None when the
        server has no page at that address: it answers with an error code in the body."""
        path = f"/api/workspace/published/{info['namespace']}/{info['publish_name']}/blob"
        try:
            with urllib.request.urlopen(self.appf.server.url + path, timeout=30) as response:
                body = response.read()
        except urllib.error.HTTPError:
            return None
        try:
            answer = json.loads(body)
        except ValueError:
            return body
        return None if isinstance(answer, dict) and answer.get("code", 0) != 0 else body


def a_page_is_published_with_the_web_app_defaults(page):
    page.append("Hello from appf")
    shown = page.appf.run("page", "publish", page.id)
    published = Published(page)
    info = published.info(page.id)
    need(info["url"] in shown and "anyone with the address" in shown, shown)
    same(info["url"], f"{page.appf.server.url}/{info['namespace']}/{info['publish_name']}")
    same((info["comments_enabled"], info["duplicate_enabled"]), (True, True))
    need(b"Hello from appf" in (published.public_text(info) or b""), "the copy lacks the text")


def a_page_is_published_with_its_settings(page):
    name = f"tc201-{page.id[:8]}"
    page.appf.run("page", "publish", page.id, "--name", name, "--comments", "off",
                  "--duplicate", "off")
    info = Published(page).info(page.id)
    same((info["publish_name"], info["comments_enabled"], info["duplicate_enabled"]),
         (name, False, False))


def publishing_again_updates_the_public_copy(page):
    page.append("First words")
    page.appf.run("page", "publish", page.id)
    published = Published(page)
    before = published.info(page.id)
    page.append("Later words")
    need(b"Later words" not in (published.public_text(before) or b""), "it changed alone")
    page.appf.run("page", "publish", page.id)
    after = published.info(page.id)
    same(after["publish_name"], before["publish_name"])
    need(b"Later words" in (published.public_text(after) or b""), "the copy was not updated")


def a_published_page_is_renamed_and_keeps_other_settings(page):
    page.appf.run("page", "publish", page.id, "--comments", "off")
    published = Published(page)
    old = published.info(page.id)
    name = f"tc203-{page.id[:8]}"
    page.appf.run("page", "publish", page.id, "--name", name, "--duplicate", "off")
    new = published.info(page.id)
    same((new["publish_name"], new["comments_enabled"], new["duplicate_enabled"]),
         (name, False, False))
    need(published.public_text(new) is not None, "the new address does not answer")
    same(published.public_text(old), None)


def a_wrong_or_taken_publish_name_is_refused(page):
    name = f"tc204-{page.id[:8]}"
    page.appf.run("page", "publish", page.id, "--name", name)
    other = page.sibling("TC-204 other")
    page.appf.refuses("page", "publish", other, "--name", name, because="existing published view")
    page.appf.refuses("page", "publish", other, "--name", "two words", because="web address")
    page.appf.refuses("page", "publish", other, "--name", "", because="cannot be empty")
    shown = page.appf.run("page", "published", other)
    need("not published" in shown, shown)


def published_pages_are_listed_with_their_address(page):
    page.appf.run("page", "publish", page.id)
    hidden = page.sibling("TC-205 not published")
    listed = json.loads(page.appf.run("--json", "page", "published"))
    ids = [item["view_id"] for item in listed]
    need(page.id in ids and hidden not in ids, ids)
    mine = next(item for item in listed if item["view_id"] == page.id)
    same(mine["url"], Published(page).info(page.id)["url"])
    shown = page.appf.run("page", "published")
    need(mine["url"] in shown, shown)


def unpublishing_needs_a_yes_and_ends_the_address(page):
    page.append("Soon gone")
    page.appf.run("page", "publish", page.id)
    published = Published(page)
    info = published.info(page.id)
    page.appf.refuses("page", "unpublish", page.id, because="--yes")
    need(published.public_text(info) is not None, "a refused unpublish took the page off")
    page.appf.run("page", "unpublish", page.id, "--yes")
    same(published.public_text(info), None)
    same(published.info(page.id), None)
    page.appf.refuses("page", "unpublish", page.id, "--yes", because="not published")


def a_database_page_is_published(page):
    shop = page.sibling("TC-207 shop", "grid")
    page.appf.run("db", "row", "add", shop, "--cell", "Name=Public row")
    page.appf.run("page", "publish", shop)
    info = Published(page).info(shop)
    meta = page.appf.server.request(
        f"/api/workspace/v1/published/{info['namespace']}/{info['publish_name']}")["data"]
    same((meta["view"]["view_id"], meta["view"]["layout"]), (shop, 1))
    rows = json.loads(Published(page).public_text(info))["database_row_collabs"]
    need(any(b"Public row" in bytes(row) for row in rows.values()), "the public copy lacks the row")


def shared_with(page):
    return json.loads(page.appf.run("--json", "page", "share", "list", page.id))["shared_with"]


def person(page, email):
    found = [item for item in shared_with(page) if item["email"] == email]
    need(len(found) <= 1, f"{email} is listed twice: {found}")
    return found[0] if found else None


def a_page_is_shared_with_a_person(page):
    page.appf.run("page", "share", "add", page.id, "friend@example.com", "--access", "comment")
    friend = person(page, "friend@example.com")
    same((friend["access_level"], friend["role"], friend["pending_invitation"]),
         (20, "Guest", True))
    shown = page.appf.run("page", "share", "list", page.id)
    need("friend@example.com  can comment  Guest  pending" in shown, shown)


def the_access_of_a_person_is_changed(page):
    page.appf.run("page", "share", "add", page.id, "friend@example.com")
    same(person(page, "friend@example.com")["access_level"], 10)
    page.appf.run("page", "share", "add", page.id, "friend@example.com", "--access", "edit")
    same(person(page, "friend@example.com")["access_level"], 30)
    page.appf.run("page", "share", "add", page.id, "friend@example.com", "--access", "full")
    same(person(page, "friend@example.com")["access_level"], 50)


def access_is_taken_away_after_a_yes(page):
    page.appf.run("page", "share", "add", page.id, "friend@example.com", "other@example.com")
    page.appf.refuses("page", "share", "rm", page.id, "friend@example.com", because="--yes")
    need(person(page, "friend@example.com"), "a refused rm took the access away")
    page.appf.run("page", "share", "rm", page.id, "friend@example.com", "--yes")
    same(person(page, "friend@example.com"), None)
    need(person(page, "other@example.com"), "the other person lost access too")


def general_access_and_the_link_of_a_page(page):
    answer = json.loads(page.appf.run("--json", "page", "share", "list", page.id))
    same((answer["general_access"]["anyone_in_workspace"],
          answer["general_access"]["access_level"]), (True, 30))
    owner = [item for item in answer["shared_with"] if item["role"] == "Owner"]
    same([(item["email"], item["access_level"]) for item in owner],
         [(page.appf.server.email, 50)])
    shown = page.appf.run("page", "share", "list", page.id)
    need(shown.startswith("general access: anyone at My Workspace: can edit"), shown)
    workspace = json.loads(page.appf.run("--json", "workspaces"))[0]["workspace_id"]
    same(page.appf.run("page", "share", "link", page.id),
         f"{page.appf.server.url}/app/{workspace}/{page.id}")


def what_is_not_an_email_or_a_free_seat_is_refused(page):
    page.appf.refuses("page", "share", "add", page.id, "friend", because="not an email address")
    page.appf.refuses("members", "invite", "user@example.com", because="Seat limit reached")
    page.appf.refuses("members", "role", "user@example.com", "member", because="User not found")


def members_and_the_invite_link(page):
    members = json.loads(page.appf.run("--json", "members", "list"))
    same([(item["email"], item["role"]) for item in members], [(page.appf.server.email, "Owner")])
    shown = page.appf.run("members", "list")
    need(page.appf.server.email in shown and "Owner" in shown, shown)
    first = page.appf.run("members", "link")
    need(first.startswith(f"{page.appf.server.url}/app/invited/"), first)
    same(page.appf.run("members", "link"), first)
    new = page.appf.run("members", "link", "--new")
    need(new != first and new.startswith(f"{page.appf.server.url}/app/invited/"), new)


def removing_a_member_needs_a_yes(page):
    page.appf.refuses("members", "rm", "user@example.com", because="--yes")
    page.appf.run("members", "rm", "user@example.com", "--yes")
    same(len(json.loads(page.appf.run("--json", "members", "list"))), 1)


case(200, "appf publishes a page to the web as the Publish tab does, and prints its address",
     a_page_is_published_with_the_web_app_defaults)
case(201, "appf publishes a page with a name of its own, without comments and duplicating",
     a_page_is_published_with_its_settings)
case(202, "appf publishes a page again: the public copy shows the page as it is now",
     publishing_again_updates_the_public_copy)
case(203, "appf renames a published page and changes one setting, keeping the others",
     a_published_page_is_renamed_and_keeps_other_settings)
case(204, "appf refuses a publish name that is taken or cannot be part of an address",
     a_wrong_or_taken_publish_name_is_refused)
case(205, "appf lists the published pages of the workspace with their public address",
     published_pages_are_listed_with_their_address)
case(206, "appf takes a page off the web only after a yes, and its address stops working",
     unpublishing_needs_a_yes_and_ends_the_address)
case(207, "appf publishes a database page with its rows", a_database_page_is_published)
case(208, "appf shares a page with a person who can comment; they are a pending guest",
     a_page_is_shared_with_a_person)
case(209, "appf changes the access of a person to a page", the_access_of_a_person_is_changed)
case(210, "appf takes away the access of one person only after a yes",
     access_is_taken_away_after_a_yes)
case(211, "appf shows the general access of a page, as its space gives it, and copies its link",
     general_access_and_the_link_of_a_page)
case(212, "appf refuses an email that is not one, and says why the server refuses a seat",
     what_is_not_an_email_or_a_free_seat_is_refused)
case(213, "appf lists the members of the workspace and prints its invite link, new on demand",
     members_and_the_invite_link)
case(214, "appf removes someone from the workspace only after a yes",
     removing_a_member_needs_a_yes)


# The place of a row, its copy, its icon and its cover, as the row menu and the open row of the web
# app change them.


def names_in(shop, view):
    rows = json.loads(shop.appf.run("--json", "db", "rows", view, "--as-view"))
    return [row["cells"]["Name"] for row in rows]


def second_tab(shop):
    return shop.appf.run("db", "view", "add", shop.id, "--layout", "grid", "--name", "Second").split()[0]


def added(shop, *arguments):
    return json.loads(shop.appf.run("--json", "db", "row", "add", shop.id, *arguments))["id"]


def row_look(shop, row):
    answer = json.loads(shop.appf.run("--json", "db", "row", "get", shop.id, row))
    return answer["icon"], answer["cover"]


def a_new_row_goes_above_or_below_a_row_in_every_view(page):
    shop = Shop(page)
    second = second_tab(shop)
    added(shop, "--cell", "Name=Fig", "--before", shop.ids["Pear"])
    added(shop, "--cell", "Name=Kiwi", "--after", shop.ids["Apple"])
    for view in shop.id, second:
        same(names_in(shop, view), ["Apple", "Kiwi", "Fig", "Pear", "Plum"])
    shop.appf.refuses("db", "row", "add", shop.id, "--cell", "Name=Lime", "--after",
                      "00000000-0000-0000-0000-000000000000", because="No row was created")
    same(len(shop.rows()), 5)


def a_row_moves_in_one_view_only(page):
    shop = Shop(page)
    second = second_tab(shop)
    shop.run("row", "move", second, shop.ids["Plum"], "--before", shop.ids["Apple"])
    same(names_in(shop, second), ["Plum", "Apple", "Pear"])
    same(names_in(shop, shop.id), ["Apple", "Pear", "Plum"])
    shop.run("row", "move", second, shop.ids["Plum"], "--after", shop.ids["Pear"])
    same(names_in(shop, second), ["Apple", "Pear", "Plum"])
    shop.appf.refuses("db", "row", "move", second, shop.ids["Plum"], "--after", shop.ids["Plum"],
                      because="before or after itself")


def a_copy_of_a_row_comes_just_below_it(page):
    shop = Shop(page)
    second = second_tab(shop)
    apple = shop.ids["Apple"]
    shop.run("row", "icon", shop.id, apple, "🍎")
    shop.run("row", "cover", shop.id, apple, "green")
    copy = json.loads(shop.appf.run("--json", "db", "row", "duplicate", shop.id, apple))["id"]
    for view in shop.id, second:
        same(names_in(shop, view), ["Apple", "Apple", "Pear", "Plum"])
    cells = {row["id"]: row["cells"] for row in shop.rows()}
    same(cells[copy], cells[apple])
    same(row_look(shop, copy), row_look(shop, apple))
    noted = added(shop, "--cell", "Name=Notes", "--doc", "Bring a basket")
    copy = json.loads(shop.appf.run("--json", "db", "row", "duplicate", shop.id, noted))["id"]
    answer = json.loads(shop.appf.run("--json", "db", "row", "get", shop.id, copy))
    same(answer["doc"], "Bring a basket")
    same(names_in(shop, shop.id)[-2:], ["Notes", "Notes"])


def a_row_gets_an_icon_and_loses_it(page):
    shop = Shop(page)
    pear = shop.ids["Pear"]
    shop.run("row", "icon", shop.id, pear, "🍐")
    same(row_look(shop, pear)[0], "🍐")
    need("icon:  🍐" in shop.run("row", "get", shop.id, pear), "the icon is not shown")
    shop.run("row", "icon", shop.id, pear, "--remove")
    same(row_look(shop, pear)[0], None)
    shop.appf.refuses("db", "row", "icon", shop.id, pear, "pear", because="not an emoji")


def a_row_gets_a_cover_and_loses_it(page):
    shop = Shop(page)
    plum = shop.ids["Plum"]
    shop.run("row", "cover", shop.id, plum, "aqua")
    same(row_look(shop, plum)[1], {"cover_type": 0, "data": "appflowy_them_color_tint8", "offset": 0})
    shop.run("row", "cover", shop.id, plum, "gradient2")
    same(row_look(shop, plum)[1]["cover_type"], 3)
    shop.run("row", "cover", shop.id, plum, "--url", f"{SITE}/plum.png")
    same(row_look(shop, plum)[1], {"cover_type": 1, "data": f"{SITE}/plum.png", "offset": 0})
    need(f"cover: image {SITE}/plum.png" in shop.run("row", "get", shop.id, plum), "the cover is not shown")
    shop.run("row", "cover", shop.id, plum, "--remove")
    same(row_look(shop, plum)[1], None)
    shop.appf.refuses("db", "row", "cover", shop.id, plum, "violet", because="not a cover colour")


case(220, "appf puts a new row above or below a row in every view that has it, as the row menu's "
     "Insert record above and below do", a_new_row_goes_above_or_below_a_row_in_every_view)
case(221, "appf moves a row in one view only, as dragging it in the web app does", a_row_moves_in_one_view_only)
case(222, "appf duplicates a row with its cells, look and document, just below it in every view",
     a_copy_of_a_row_comes_just_below_it)
case(223, "appf sets and removes the icon of a row", a_row_gets_an_icon_and_loses_it)
case(224, "appf sets and removes the cover of a row: a colour, a gradient, an image", a_row_gets_a_cover_and_loses_it)


# Lock a page, set its width, and go back to a saved version: the "..." menu of a page.


def page_view(page, view_id=None):
    return json.loads(page.appf.run("--json", "page", "info", view_id or page.id))


def texts(page):
    return [block.text for block in page.blocks()]


def a_locked_page_keeps_its_text(page):
    page.append("Kept")
    page.appf.run("page", "lock", page.id)
    need(page_view(page)["is_locked"] is True, page_view(page))
    block = page.only_block().id
    page.appf.refuses("doc", "append", page.id, "More", because="is locked")
    page.appf.refuses("doc", "set-text", page.id, "--", block, "Changed", because="is locked")
    page.appf.refuses("doc", "rm-block", page.id, block, because="is locked")
    page.appf.refuses("doc", "add", page.id, "heading1", "Title", because="is locked")
    same(texts(page), ["Kept"])


def a_locked_page_takes_a_comment(page):
    page.append("Read me")
    page.appf.run("page", "lock", page.id)
    page.appf.run("doc", "comment", "add", page.id, page.only_block().id, "Looks good")
    shown = page.appf.run("doc", "comment", "list", page.id)
    need("Looks good" in shown, shown)


def an_unlocked_page_takes_changes_again(page):
    page.append("One")
    page.appf.run("page", "lock", page.id)
    page.appf.run("page", "unlock", page.id)
    need(not page_view(page)["is_locked"], page_view(page))
    page.append("Two")
    same(texts(page), ["One", "Two"])


def a_lock_keeps_the_icon_and_the_cover(page):
    page.appf.run("page", "icon", page.id, "🚀")
    page.appf.run("page", "cover", page.id, "blue")
    before = page.look()
    page.appf.run("page", "lock", page.id)
    same(page.look(), before)
    page.appf.run("page", "unlock", page.id)
    same(page.look(), before)


def only_a_document_is_locked_or_given_a_width(page):
    grid = page.sibling("Grid", "grid")
    for command in (("lock",), ("width",), ("history",)):
        arguments = ("page", *command, grid, *(("full",) if command == ("width",) else ()))
        page.appf.refuses(*arguments, because="only for document pages")
    page.appf.refuses("page", "lock", "General", because="is a space")


def a_page_takes_the_widths_of_the_web_app(page):
    page.appf.run("page", "cover", page.id, "blue")
    page.appf.run("page", "width", page.id, "full")
    extra = page_view(page)["extra"]
    same(extra["document_width"], {"mode": "full"})
    same(extra["cover"]["value"], AZURE)
    page.appf.run("page", "width", page.id, "1200")
    same(page_view(page)["extra"]["document_width"], {"mode": "fixed", "max_width": 1200})
    need("width:       1200 px" in page.appf.run("page", "info", page.id), "no width line")
    page.appf.run("page", "width", page.id, "default")
    extra = page_view(page)["extra"]
    need("document_width" not in extra, extra)
    same(extra["cover"]["value"], AZURE)


def a_width_out_of_range_or_on_a_locked_page_is_refused(page):
    for width in ("479", "1921", "wide"):
        page.appf.refuses("page", "width", page.id, width, because="from 480 to 1920")
    page.appf.run("page", "lock", page.id)
    page.appf.refuses("page", "width", page.id, "full", because="is locked")
    need("document_width" not in (page_view(page).get("extra") or {}), page_view(page))


def the_history_lists_saved_versions_and_shows_one(page):
    shown = page.appf.run("page", "history", page.id)
    need("(no versions" in shown, shown)
    page.append("First draft")
    draft = page.appf.server.save_version(page.id, "Draft")
    page.append("Added later")
    versions = json.loads(page.appf.run("--json", "page", "history", page.id))
    same([(v["version"], v["name"]) for v in versions], [(draft, "Draft")])
    need("Draft" in page.appf.run("page", "history", page.id), "the name is not listed")
    then = page.appf.run("page", "history", page.id, "--show", draft)
    need("First draft" in then and "Added later" not in then, then)


def a_page_goes_back_to_a_version_and_keeps_the_text_it_had(page):
    page.append("First draft")
    draft = page.appf.server.save_version(page.id, "Draft")
    page.append("Added later")
    page.appf.run("page", "restore-version", page.id, draft)
    same(texts(page), ["First draft"])
    versions = json.loads(page.appf.run("--json", "page", "history", page.id))
    need(len(versions) == 2 and versions[1]["version"] == draft, versions)
    kept = page.appf.run("page", "history", page.id, "--show", versions[0]["version"])
    need("Added later" in kept, kept)
    page.append("After the restore")
    page.appf.run("doc", "set-text", page.id, "--", page.blocks()[0].id, "Edited")
    same(texts(page), ["Edited", "After the restore"])


def an_unknown_version_is_refused(page):
    page.append("Text")
    page.appf.server.save_version(page.id, "Only")
    unknown = "01a28486-0000-7000-8000-000000000000"
    page.appf.refuses("page", "history", page.id, "--show", unknown, because="has no version")
    page.appf.refuses("page", "restore-version", page.id, unknown, because="has no version")
    page.appf.refuses("page", "restore-version", page.id, "first", because="is not a version id")
    same(texts(page), ["Text"])


case(230, "appf locks a page, and then refuses to change its text, as the web app does",
     a_locked_page_keeps_its_text)
case(231, "appf adds a comment to a locked page, as the web app lets you",
     a_locked_page_takes_a_comment)
case(232, "appf unlocks a page, and its text takes changes again", an_unlocked_page_takes_changes_again)
case(233, "appf locks and unlocks a page and keeps its icon and cover", a_lock_keeps_the_icon_and_the_cover)
case(234, "appf locks, sizes and lists versions of document pages only, as the web app's menu",
     only_a_document_is_locked_or_given_a_width)
case(235, "appf sets the document width to full, a width in pixels and back to default, keeping "
     "the cover", a_page_takes_the_widths_of_the_web_app)
case(236, "appf refuses a width out of 480 to 1920, and any width on a locked page",
     a_width_out_of_range_or_on_a_locked_page_is_refused)
case(237, "appf lists the saved versions of a page and shows one as Markdown",
     the_history_lists_saved_versions_and_shows_one)
case(238, "appf restores a version, keeps the text the page had as a new version, and writes to "
     "the page after it", a_page_goes_back_to_a_version_and_keeps_the_text_it_had)
case(239, "appf refuses a version a page does not have", an_unknown_version_is_refused)


# Import a CSV file as a grid, the notifications of the bell, Restore All in the trash.

FRUIT = ('Name,Count,Done,When,Site,Note\n'
         'Apple,3,true,2026-01-05,https://example.com,"red, sweet"\n'
         'Pear,10,no,2026-02-01 10:30,https://example.org,"two\nlines"\n')
READER = "reader@example.com"


def imported(page, file_name, content, *options):
    answer = json.loads(page.appf.run("--json", "import", page.id,
                                      page.appf.file(file_name, content), *options))
    children = json.loads(page.appf.run("--json", "ls", page.id))
    same([(child["view_id"], child["name"]) for child in children][-1:],
         [(answer["page_view_id"], answer["name"])])
    return answer


def a_csv_file_becomes_a_grid_named_after_it(page):
    answer = imported(page, "fruit.csv", FRUIT)
    same((answer["name"], answer["rows"]), ("fruit", 2))
    fields = json.loads(page.appf.run("--json", "db", "fields", answer["page_view_id"]))
    same(sorted((field["name"], field["field_type"], field["is_primary"]) for field in fields),
         [("Count", "Number", False), ("Done", "Checkbox", False), ("Name", "RichText", True),
          ("Note", "RichText", False), ("Site", "URL", False), ("When", "DateTime", False)])
    rows = json.loads(page.appf.run("--json", "db", "rows", answer["view_id"]))
    same([(row["cells"]["Name"], row["cells"]["Count"], row["cells"]["Done"], row["cells"]["Note"])
          for row in rows],
         [("Apple", "3", True, "red, sweet"), ("Pear", "10", False, "two\nlines")])


def a_csv_import_takes_a_title(page):
    answer = imported(page, "data.csv", "Title\nOne\n", "--title", "Reading list")
    same((answer["name"], answer["rows"]), ("Reading list", 1))
    shown = page.appf.run("import", page.id, page.appf.file("more.csv", "Title\nOne\nTwo\n"))
    lines = shown.splitlines()
    need(len(lines) == 2 and lines[0].endswith("  more"), shown)
    same(lines[1], "1 database imported, 2 rows")


def a_csv_file_the_server_refuses_says_why(page):
    page.appf.refuses("import", page.id, page.appf.file("bad.csv", "a,b\n1,2,3\n"),
                      because="column count mismatch")
    page.appf.refuses("import", page.id, page.appf.file("empty.csv", ""),
                      because="content_length must be greater than 0")
    page.appf.refuses("import", page.id, page.appf.file("ok.csv", "a\n1\n"), "--no-assets",
                      because="--no-assets is for Markdown")
    same(json.loads(page.appf.run("--json", "ls", page.id)), [])


def reader_of(page):
    """The second user, who can read the page, and the workspace of the test user. The page is
    shared before the user signs up: the server has one seat, so they join as a guest. It lets a
    page mention them a moment later."""
    workspace = json.loads(page.appf.run("--json", "workspaces"))[0]["workspace_id"]
    page.appf.run("page", "share", "add", page.id, READER)
    reader = page.appf.someone_else(READER)
    for _ in range(60):
        result = page.appf.start(("doc", "append", page.id, f"@[Reader](person:{READER})"))
        if result.returncode == 0:
            return reader, workspace
        need("No member" in result.stderr, result.stderr)
        time.sleep(1)
    raise Broken("the reader never became someone the page can mention")


def inbox(reader, workspace, *options):
    answer = json.loads(reader.run("--json", "-w", workspace, "inbox", *options))
    return answer["notifications"]


def mention(page, reader, workspace, text):
    """Mentions the reader on the page, and waits for the notification. Returns its id."""
    page.appf.run("doc", "append", page.id, f"{text} @[Reader](person:{READER})",
                  "--notify")
    for _ in range(30):
        found = [item for item in inbox(reader, workspace)
                 if item["type"] == "mention" and item["view_id"] == page.id
                 and not item["is_read"]]
        if found:
            return found[0]["id"]
        time.sleep(1)
    raise Broken("no mention reached the inbox of the reader")


def a_mention_reaches_the_inbox_of_the_person(page):
    reader, workspace = reader_of(page)
    found = mention(page, reader, workspace, "Hello")
    unread = inbox(reader, workspace, "--unread")
    need(found in [item["id"] for item in unread], unread)
    shown = reader.run("-w", workspace, "inbox", "--unread")
    need(any(line.startswith("*") and found in line and "mention" in line
             and page.appf.server.email in line for line in shown.splitlines()), shown)
    same([item for item in inbox(page.appf, workspace) if item["view_id"] == page.id], [])


def notifications_are_marked_as_read(page):
    reader, workspace = reader_of(page)
    first = mention(page, reader, workspace, "First")
    second = mention(page, reader, workspace, "Second")
    reader.run("-w", workspace, "inbox", "read", first)
    unread = [item["id"] for item in inbox(reader, workspace, "--unread")]
    need(first not in unread and second in unread, unread)
    reader.run("-w", workspace, "inbox", "read", "--all")
    same(inbox(reader, workspace, "--unread"), [])
    same(json.loads(reader.run("--json", "-w", workspace, "inbox"))["unread_count"], 0)


def notifications_are_archived(page):
    reader, workspace = reader_of(page)
    first = mention(page, reader, workspace, "First")
    second = mention(page, reader, workspace, "Second")
    reader.run("-w", workspace, "inbox", "archive", first)
    listed = [item["id"] for item in inbox(reader, workspace)]
    need(first not in listed and second in listed, listed)
    need(first in [item["id"] for item in inbox(reader, workspace, "--archived")], "not archived")
    reader.run("-w", workspace, "inbox", "archive", "--all")
    same(inbox(reader, workspace), [])
    archived = [item["id"] for item in inbox(reader, workspace, "--archived")]
    need(first in archived and second in archived, archived)


def an_unknown_notification_is_refused(page):
    reader, workspace = reader_of(page)
    found = mention(page, reader, workspace, "Keep")
    unknown = "00000000-0000-4000-8000-000000000000"
    reader.refuses("-w", workspace, "inbox", "read", found, unknown, because="Nothing was changed")
    reader.refuses("-w", workspace, "inbox", "archive", "nope", because="not a notification id")
    need(found in [item["id"] for item in inbox(reader, workspace, "--unread")],
         "a refused command changed the notification")


def restore_all_empties_the_trash(page):
    first = page.appf.create(page.id, "First")
    second = page.appf.create(page.id, "Second")
    inner = page.appf.create(first, "Inner")
    page.appf.run("page", "trash", first)
    page.appf.run("page", "trash", second)
    shown = page.appf.run("page", "restore", "--all")
    need(f"restored {first}  First" in shown and f"restored {second}  Second" in shown, shown)
    same(page.appf.run("trash", "list"), "(trash is empty)")
    same(sorted(child["view_id"] for child in json.loads(page.appf.run("--json", "ls", page.id))),
         sorted([first, second]))
    same([child["view_id"] for child in json.loads(page.appf.run("--json", "ls", first))], [inner])
    same(page.appf.run("page", "restore", "--all"), "The trash is empty; nothing was restored.")


case(240, "appf imports a CSV file as a new grid under a page, named after the file, with the "
     "field types the web app's Import > CSV gives", a_csv_file_becomes_a_grid_named_after_it)
case(241, "appf names an imported grid with --title and prints the new page and its rows",
     a_csv_import_takes_a_title)
case(242, "appf says why the server refuses a CSV file, and makes no page",
     a_csv_file_the_server_refuses_says_why)
case(243, "appf lists a mention in the Inbox and Unread tabs of the person mentioned",
     a_mention_reaches_the_inbox_of_the_person)
case(244, "appf marks one notification, then all, as read", notifications_are_marked_as_read)
case(245, "appf archives one notification, then all; the Archived tab lists them",
     notifications_are_archived)
case(246, "appf refuses a notification id it cannot find, and changes nothing",
     an_unknown_notification_is_refused)
case(247, "appf takes every page out of the trash with their sub-pages (Restore All)",
     restore_all_empties_the_trash)


# Quick notes, a PDF of a page, recent pages, the name of the workspace and the settings of the
# account, as the sidebar, Share > Export as and Settings of the web app change them.


def as_the_web_app(page, path, body=None):
    """Sends what the web app sends, signed in as the test user. Returns the data of the answer."""
    server = page.appf.server
    account = {"email": server.email, "password": server.password}
    token = server.request("/gotrue/token?grant_type=password", account)["access_token"]
    return server.request(path, body, token).get("data")


def workspace_id(page):
    return json.loads(page.appf.run("--json", "workspaces"))[0]["workspace_id"]


def notes(page):
    return {note["id"]: note for note in json.loads(page.appf.run("--json", "note", "list"))}


def a_note_is_written_listed_and_read_as_markdown(page):
    text = "Shopping list\n\n- milk\n  - oat\n\n- [ ] call **Sam**\n"
    note = page.appf.run("note", "add", f"--content={text}")
    need(f"{note}" in page.appf.run("note", "list") and "Shopping list" in page.appf.run("note", "list"),
         "the note is not listed with its title")
    same(page.appf.run("note", "get", note), text.strip())
    blocks = notes(page)[note]["data"]
    same([block["type"] for block in blocks], ["paragraph", "bulleted_list", "todo_list"])
    same(blocks[1]["children"][0]["delta"], [{"insert": "oat"}])
    same(blocks[2]["data"], {"checked": False})


def a_note_is_replaced_and_deleted_after_a_yes(page):
    note = page.appf.run("note", "add", "--content=first")
    page.appf.run("note", "set", note, "--content=# second")
    same(notes(page)[note]["data"], [{"type": "heading", "data": {"level": 1},
                                      "delta": [{"insert": "second"}], "children": []}])
    page.appf.refuses("note", "rm", note, because="--yes")
    page.appf.run("note", "rm", note, "--yes")
    need(note not in notes(page), "the note is still there")
    page.appf.refuses("note", "get", note, because="no quick note")


def a_note_of_the_web_app_is_read(page):
    workspace = workspace_id(page)
    data = [{"type": "paragraph", "delta": [{"insert": "Call ", "attributes": {}},
                                            {"insert": "Sam", "attributes": {"italic": True}}],
             "children": []},
            {"type": "numbered_list", "delta": [{"insert": "bread"}], "children": []}]
    note = as_the_web_app(page, f"/api/workspace/{workspace}/quick-note", {"data": data})["id"]
    same(page.appf.run("note", "get", note), "Call *Sam*\n\n1. bread")
    need("Call Sam" in page.appf.run("note", "list"), "the title is not the first line")
    page.appf.run("note", "rm", note, "--yes")


def pdf_of(page, *arguments):
    shown = page.appf.run("export", *arguments, "--format", "pdf")
    path = shown.removeprefix("Wrote ")
    with open(os.path.join(page.appf.folder, path), "rb") as file:
        return path, file.read()


def a_page_is_exported_as_a_pdf(page):
    page.append("Hello **PDF**")
    path, content = pdf_of(page, page.id, "-o", "tc253")
    same(path, "tc253.pdf")
    need(content.startswith(b"%PDF") and b"MediaBox [0 0 595" in content, "not an A4 PDF")
    again, _ = pdf_of(page, page.id, "-o", "tc253.pdf", "--no-linked-pages")
    same(again, "tc253 (2).pdf")


def a_database_view_is_exported_on_the_paper_asked_for(page):
    shop = page.sibling("TC-254 shop", "grid")
    _, content = pdf_of(page, shop, "-o", "tc254.pdf", "--page-size", "letter", "--landscape")
    need(b"MediaBox [0 0 792 612]" in content, "the paper is not letter on its side")
    _, content = pdf_of(page, shop, "-o", "tc254.pdf")
    need(b"MediaBox [0 0 595" in content, "the paper is not A4")


def pdf_options_of_the_other_kind_of_view_are_refused(page):
    shop = page.sibling("TC-255 shop", "grid")
    page.appf.refuses("export", page.id, "--format", "pdf", "-o", "x", "--landscape",
                      because="for a database view")
    page.appf.refuses("export", shop, "--format", "pdf", "-o", "x", "--no-linked-pages",
                      because="for a page")
    page.appf.refuses("export", "General", "--format", "pdf", "-o", "x", because="A space has no PDF")
    page.appf.refuses("export", page.id, "-o", "x", "--landscape", because="--format pdf")


def recent_pages_are_the_ones_opened_in_the_web_app(page):
    workspace = workspace_id(page)
    other = page.sibling("TC-256 other")
    page.appf.run("doc", "get", other)
    recent = [view["view_id"] for view in json.loads(page.appf.run("--json", "page", "recent"))]
    need(other not in recent, "reading a page with appf made it recent")
    for opened in other, page.id:
        as_the_web_app(page, f"/api/workspace/{workspace}/add-recent-pages", {"recent_view_ids": [opened]})
        time.sleep(1.1)
    recent = [view["view_id"] for view in json.loads(page.appf.run("--json", "page", "recent"))]
    same(recent[:2], [page.id, other])
    need("TC-256 other" in page.appf.run("page", "recent"), "the name is not shown")


def the_workspace_is_renamed(page):
    old = json.loads(page.appf.run("--json", "workspaces"))[0]["workspace_name"]
    try:
        page.appf.run("workspace", "rename", "TC-257 room")
        same(json.loads(page.appf.run("--json", "workspaces"))[0]["workspace_name"], "TC-257 room")
        page.appf.refuses("workspace", "rename", " ", because="cannot be empty")
    finally:
        page.appf.run("workspace", "rename", old)


def account_settings_change_and_the_others_stay(page):
    before = json.loads(page.appf.run("--json", "account"))
    as_the_web_app(page, "/api/user/update", {"metadata": {"icon_url": "tc258"}})
    page.appf.run("account", "set", "--date-format", "dmy", "--time-format", "24",
                  "--start-week-on", "monday", "--language", "de-DE", "--timezone", "Europe/Berlin")
    metadata = json.loads(page.appf.run("--json", "account"))["metadata"]
    same({key: metadata.get(key) for key in ("date_format", "time_format", "start_week_on",
                                              "language", "icon_url")},
         {"date_format": 4, "time_format": 1, "start_week_on": 1, "language": "de-DE",
          "icon_url": "tc258"})
    same(metadata["timezone"]["timezone"], "Europe/Berlin")
    shown = page.appf.run("account")
    for line in ("Day/Month/Year", "24 hour", "Monday", "de-DE", "Europe/Berlin"):
        need(line in shown, f"{line} is not shown: {shown}")
    page.appf.run("account", "set", "--name", "TC-258 person")
    same(json.loads(page.appf.run("--json", "account"))["name"], "TC-258 person")
    same(json.loads(page.appf.run("--json", "account"))["metadata"]["language"], "de-DE")
    page.appf.run("account", "set", "--name", before["name"], "--language", "en")


def wrong_account_settings_are_refused(page):
    page.appf.refuses("account", "set", "--language", "xx", because="not a language of the web app")
    page.appf.refuses("account", "set", "--timezone", "Paris time", because="not a time zone")
    page.appf.refuses("account", "set", because="required")


def zipped(files):
    """A .zip file in memory, with these names and texts."""
    content = io.BytesIO()
    with zipfile.ZipFile(content, "w") as archive:
        for name, text in files.items():
            archive.writestr(name, text)
    return content.getvalue()


WORD_MAIN = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
WORD_PACKAGE = "http://schemas.openxmlformats.org/package/2006"
WORD_DOCUMENT = "application/vnd.openxmlformats-officedocument.wordprocessingml"


def word_file(heading, *runs):
    """A small .docx: a heading, then one paragraph of runs, each (text, bold)."""
    styles = f'<w:styles xmlns:w="{WORD_MAIN}"><w:style w:type="paragraph" w:styleId="Heading1">' \
             '<w:name w:val="heading 1"/></w:style></w:styles>'
    words = "".join(f'<w:r>{"<w:rPr><w:b/></w:rPr>" if bold else ""}'
                    f'<w:t xml:space="preserve">{text}</w:t></w:r>' for text, bold in runs)
    body = f'<w:document xmlns:w="{WORD_MAIN}"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/>' \
           f'</w:pPr><w:r><w:t>{heading}</w:t></w:r></w:p><w:p>{words}</w:p></w:body></w:document>'
    relation = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    return zipped({
        "[Content_Types].xml":
            f'<Types xmlns="{WORD_PACKAGE}/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/>'
            f'<Override PartName="/word/document.xml" ContentType="{WORD_DOCUMENT}.document.main+xml"/>'
            f'<Override PartName="/word/styles.xml" ContentType="{WORD_DOCUMENT}.styles+xml"/></Types>',
        "_rels/.rels":
            f'<Relationships xmlns="{WORD_PACKAGE}/relationships"><Relationship Id="rId1" '
            f'Type="{relation}/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels":
            f'<Relationships xmlns="{WORD_PACKAGE}/relationships"><Relationship Id="rId1" '
            f'Type="{relation}/styles" Target="styles.xml"/></Relationships>',
        "word/document.xml": body,
        "word/styles.xml": styles,
    })


NOTION_EXPORT = {
    "Trip plan 0a1b2c3d4e5f60718293a4b5c6d7e8f9.md":
        "# Trip plan\n\nPack a **tent** and boots.\n\n"
        "[Day one](Trip%20plan%200a1b2c3d4e5f60718293a4b5c6d7e8f9/Day%20one%20112233445566778899aabbccddeeff00.md)\n",
    "Trip plan 0a1b2c3d4e5f60718293a4b5c6d7e8f9/Day one 112233445566778899aabbccddeeff00.md":
        "# Day one\n\nWalk to the lake.\n",
}


def confluence_page(title, body, breadcrumbs=""):
    return (f'<html><head><title>{title}</title></head><body><div id="page"><div id="main">'
            f'<div id="main-header">{breadcrumbs}<h1 id="title-heading" class="pagetitle">'
            f'<span id="title-text">{title}</span></h1></div><div id="content" class="view">{body}'
            '</div></div></div></body></html>')


CONFLUENCE_EXPORT = {
    "TEAM/index.html": confluence_page("Team space",
        '<div id="main-content" class="pageSection"><div class="pageSectionHeader">'
        '<h2 id="space-details" class="pageSectionTitle">Space Details:</h2></div>'
        '<table class="confluenceTable"><tr><th class="confluenceTh">Key</th><td class="confluenceTd">TEAM</td></tr>'
        '<tr><th class="confluenceTh">Name</th><td class="confluenceTd">Team space</td></tr></table></div>'
        '<div class="pageSection"><div class="pageSectionHeader"><h2 class="pageSectionTitle">Available Pages:</h2>'
        '</div><ul><li><a href="Release-notes_98305.html">Release notes</a></li></ul></div>'),
    "TEAM/Release-notes_98305.html": confluence_page("Team space : Release notes",
        '<div id="main-content" class="wiki-content group"><p>Version two adds <strong>dark mode</strong>.</p></div>',
        '<div id="breadcrumb-section"><ol id="breadcrumbs"><li><a href="index.html">Team space</a></li></ol></div>'),
}


def imported_as_pages(page, file_name, content, *options):
    """Imports a file under the page; returns the answer, after checking that the new pages it names
    are the children of the page, last."""
    answer = json.loads(page.appf.run("--json", "import", page.id, page.appf.file(file_name, content), *options))
    children = [(child["view_id"], child["name"]) for child in json.loads(page.appf.run("--json", "ls", page.id))]
    made = [(answer["view_id"], answer["name"])] if "view_id" in answer else \
        [(made["view_id"], made["name"]) for made in answer["pages"]]
    need(made, f"no page was made: {answer}")
    same(children[-len(made):], made)
    return answer


def an_html_file_becomes_a_page_named_after_it(page):
    html = ("<html><body><h1>Garden plan</h1><p>Plant <b>tomatoes</b> in May.</p>"
            "<ul><li>Water daily</li><li>Weed weekly</li></ul></body></html>")
    answer = imported_as_pages(page, "garden.html", html)
    same((answer["name"], answer["format"], answer["warnings"]), ("garden", "html", []))
    same(page.appf.run("doc", "get", answer["view_id"]),
         "# Garden plan\n\nPlant **tomatoes** in May.\n\n- Water daily\n- Weed weekly")


def a_word_file_becomes_a_page_with_the_title_given(page):
    word = word_file("Picnic list", ("Bring bread and ", False), ("cheese", True), (".", False))
    answer = imported_as_pages(page, "picnic.docx", word, "--title", "TC-281 picnic")
    same(answer["name"], "TC-281 picnic")
    same(page.appf.run("doc", "get", answer["view_id"]), "# Picnic list\n\nBring bread and **cheese**.")
    shown = page.appf.run("import", page.id, page.appf.file("again.docx", word)).splitlines()
    need(shown[0].endswith("  again") and shown[-1] == "1 page imported, 0 warnings", shown)


def a_pdf_that_appf_exported_comes_back_as_a_page(page):
    source = page.sibling("TC-282 pancakes")
    page.appf.run("doc", "append", source, "# Pancake recipe\n\nMix flour, milk and eggs.\n\n- Heat the pan\n")
    page.appf.run("export", source, "--format", "pdf", "-o", "tc282.pdf")
    with open(os.path.join(page.appf.folder, "tc282.pdf"), "rb") as file:
        answer = imported_as_pages(page, "pancakes.pdf", file.read())
    text = page.appf.run("doc", "get", answer["view_id"])
    for line in ("# Pancake recipe", "Mix flour, milk and eggs.", "- Heat the pan"):
        need(line in text, f"{line!r} is not on the page: {text}")


def a_notion_export_becomes_pages_with_their_subpages(page):
    answer = imported_as_pages(page, "notion.zip", zipped(NOTION_EXPORT), "--from", "notion")
    same([made["name"] for made in answer["pages"]], ["Trip plan"])
    same((answer["source"], answer["report"]["imported_collabs"], answer["report"]["failed_collabs"]),
         ("notion", 3, 0))
    trip = answer["pages"][0]["view_id"]
    day = [(child["view_id"], child["name"]) for child in json.loads(page.appf.run("--json", "ls", trip))]
    same([name for _, name in day], ["Day one"])
    same(page.appf.run("doc", "get", trip), f"# Trip plan\n\nPack a **tent** and boots.\n\n@[Day one]({day[0][0]})")
    same(page.appf.run("doc", "get", day[0][0]), "# Day one\n\nWalk to the lake.")


def a_confluence_export_becomes_pages(page):
    shown = page.appf.run("import", page.id, page.appf.file("confluence.zip", zipped(CONFLUENCE_EXPORT)),
                          "--from", "confluence").splitlines()
    need(shown[0].endswith("  Release notes"), shown)
    same(shown[-1], "Confluence export imported: 2 of 2 items, 0 failed, 0 skipped")
    same(page.appf.run("doc", "get", shown[0].split()[0]), "Version two adds **dark mode**.")


def imports_that_do_not_fit_are_refused_and_make_nothing(page):
    export = page.appf.file("export.zip", zipped(NOTION_EXPORT))
    page.appf.refuses("import", page.id, export, because="--from notion or --from confluence")
    page.appf.refuses("import", page.id, page.appf.file("a.html", "<p>a</p>"), "--from", "notion",
                      because="is not a .zip file")
    page.appf.refuses("import", page.id, export, "--from", "notion", "--title", "T",
                      because="are not for a Notion or Confluence export")
    page.appf.refuses("import", page.id, page.appf.file("b.docx", word_file("B", ("b", False))), "--no-assets",
                      because="--no-assets is for Markdown")
    page.appf.refuses("import", page.id, page.appf.file("broken.docx", b"not a zip"),
                      because="is not a Word (.docx) document")
    page.appf.refuses("import", page.id, page.appf.file("other.zip", zipped({"notes.txt": "hello"})),
                      "--from", "confluence", because="did not import the Confluence export")
    same(json.loads(page.appf.run("--json", "ls", page.id)), [])


def a_large_notion_export_goes_up_in_parts(page):
    export = dict(NOTION_EXPORT)
    export["Trip plan 0a1b2c3d4e5f60718293a4b5c6d7e8f9/map.bin"] = os.urandom(90 * 2**20)
    answer = imported_as_pages(page, "large.zip", zipped(export), "--from", "notion")
    same([made["name"] for made in answer["pages"]], ["Trip plan"])


case(250, "appf writes a quick note from Markdown, lists it with its first line, reads it back",
     a_note_is_written_listed_and_read_as_markdown)
case(251, "appf replaces a quick note, and deletes it only after a yes", a_note_is_replaced_and_deleted_after_a_yes)
case(252, "appf reads a quick note that the web app wrote", a_note_of_the_web_app_is_read)
case(253, "appf exports a page as a PDF, as Share > Export as does, without writing over a file",
     a_page_is_exported_as_a_pdf)
case(254, "appf exports a database view as a PDF on the paper and the side asked for",
     a_database_view_is_exported_on_the_paper_asked_for)
case(255, "appf refuses PDF options that the web app does not offer for that kind of view",
     pdf_options_of_the_other_kind_of_view_are_refused)
case(256, "appf lists the recent pages, the last opened first, and reading a page does not add it",
     recent_pages_are_the_ones_opened_in_the_web_app)
case(257, "appf renames the workspace", the_workspace_is_renamed)
case(258, "appf changes the account settings with the web app's values and keeps the others",
     account_settings_change_and_the_others_stay)
case(259, "appf refuses a language or a time zone the web app does not have", wrong_account_settings_are_refused)


# The columns of a grid: the calculations at its foot, the order, width and wrap of its fields.


def view_columns(shop, view=None):
    """The fields of a view in its order, by name."""
    answer = view_json(shop, "fields", view or shop.id)
    return {field["name"]: field for field in answer["fields"]}, [field["name"] for field in answer["fields"]]


def foot(shop, view=None):
    found, _ = view_columns(shop, view)
    return {name: (field["calculation"]["calculate"], field["calculation"]["value"])
            for name, field in found.items() if field["calculation"]}


def the_foot_of_a_grid_sums_and_counts(page):
    shop = Shop(page)
    answer = view_json(shop, "calc", shop.id, "Price", "sum")
    same((answer["calculate"], answer["value"]), ("sum", "12"))
    shop.run("view", "calc", shop.id, "Name", "count")
    shop.run("view", "calc", shop.id, "Due", "count-filled")
    same(foot(shop), {"Name": ("count", "3"), "Price": ("sum", "12"), "Due": ("count-filled", "2")})
    found, _ = view_columns(shop)
    same((found["Price"]["calculation"]["stored_value"], found["Name"]["calculation"]["stored_value"]),
         ("12", 3))
    shown = shop.run("view", "fields", shop.id)
    need(any(line.startswith("Price") and line.endswith("sum 12") for line in shown.splitlines()), shown)


def a_checkbox_foot_counts_ticks(page):
    shop = Shop(page)
    shop.run("view", "calc", shop.id, "Paid", "count-checked")
    same(foot(shop), {"Paid": ("count-checked", "1")})
    shop.run("view", "calc", shop.id, "Paid", "count-unchecked")
    same(foot(shop), {"Paid": ("count-unchecked", "2")})
    shop.appf.refuses("db", "view", "calc", shop.id, "Paid", "count-empty", because="count-checked")


def the_foot_counts_the_rows_the_filters_keep(page):
    shop = Shop(page)
    shop.run("filter", "add", shop.id, "Price > 5")
    shop.run("view", "calc", shop.id, "Price", "sum")
    shop.run("view", "calc", shop.id, "Name", "count")
    same(foot(shop), {"Name": ("count", "1"), "Price": ("sum", "10")})


def each_view_has_its_own_foot(page):
    shop = Shop(page)
    add_view(shop, "grid", "Second")
    second = tab_ids(shop)["Second"]
    shop.run("view", "calc", shop.id, "Price", "sum")
    shop.run("view", "calc", shop.id, "Price", "max")
    same(foot(shop), {"Price": ("max", "10")})
    same(foot(shop, second), {})
    shop.run("view", "calc", shop.id, "Price", "none")
    same(foot(shop), {})


def a_foot_the_field_or_the_view_cannot_have_is_refused(page):
    shop = Shop(page)
    shop.appf.refuses("db", "view", "calc", shop.id, "Name", "sum", because="It can: count, count-empty")
    add_view(shop, "board", "Board")
    board = tab_ids(shop)["Board"]
    shop.appf.refuses("db", "view", "calc", board, "Price", "sum", because="is not a grid")
    same(foot(shop), {})


def an_average_comes_with_a_note_on_the_web_app(page):
    shop = Shop(page)
    answer = view_json(shop, "calc", shop.id, "Price", "average")
    same(answer["value"], "6")
    need(any("Something went wrong" in note for note in answer["notes"]), answer)
    same(view_json(shop, "calc", shop.id, "Price", "median")["value"], "6")
    same(view_json(shop, "calc", shop.id, "Price", "min")["value"], "2")
    same(view_json(shop, "calc", shop.id, "Price", "count-empty")["notes"], [])


def a_field_moves_in_one_view(page):
    shop = Shop(page)
    add_view(shop, "grid", "Second")
    second = tab_ids(shop)["Second"]
    _, before = view_columns(shop)
    shop.run("field", "move", shop.id, "Paid", "--before", "Type")
    _, after = view_columns(shop)
    same(after, ["Name", "Paid"] + [name for name in before[1:] if name != "Paid"])
    same(view_columns(shop, second)[1], before)
    shop.run("field", "move", shop.id, "Type", "--after", "Due")
    same(view_columns(shop)[1].index("Type"), view_columns(shop)[1].index("Due") + 1)


def a_field_gets_a_width_in_one_view(page):
    shop = Shop(page)
    add_view(shop, "grid", "Second")
    second = tab_ids(shop)["Second"]
    shop.run("field", "width", shop.id, "Price", "220")
    same(view_columns(shop)[0]["Price"]["width"], 220)
    same(view_columns(shop, second)[0]["Price"]["width"], 150)
    shop.appf.refuses("db", "field", "width", shop.id, "Price", "40", because="at least 50 pixels")
    same(view_columns(shop)[0]["Price"]["width"], 220)


def a_field_wraps_and_stays_hidden(page):
    shop = Shop(page)
    shop.run("field", "hide", shop.id, "Due")
    shop.run("field", "wrap", shop.id, "Due", "on")
    found, _ = view_columns(shop)
    same((found["Due"]["wrap"], found["Due"]["visible"]), (True, False))
    shop.run("field", "show", shop.id, "Due")
    shop.run("field", "wrap", shop.id, "Due", "off")
    found, _ = view_columns(shop)
    same((found["Due"]["wrap"], found["Due"]["visible"]), (False, True))


def the_rows_of_a_view_follow_its_field_order(page):
    shop = Shop(page)
    shop.run("field", "move", shop.id, "Price", "--after", "Name")
    header = shop.run("rows", shop.id, "--as-view").splitlines()[0].split()
    same(header[:3], ["ROW", "Name", "Price"])


case(260, "appf sets the calculations at the foot of a grid and shows their values, as the web app's "
     "Calculate menu", the_foot_of_a_grid_sums_and_counts)
case(261, "appf counts the checked and the unchecked boxes at the foot of a grid", a_checkbox_foot_counts_ticks)
case(262, "appf works out the foot of a grid over the rows its filters keep",
     the_foot_counts_the_rows_the_filters_keep)
case(263, "appf changes a calculation and takes it away with none; each view has its own",
     each_view_has_its_own_foot)
case(264, "appf refuses a calculation the field does not offer, and a foot on a view that is not a grid",
     a_foot_the_field_or_the_view_cannot_have_is_refused)
case(265, "appf works out an average, a median and a min, and notes that the web app 0.22.6 does not "
     "open such a grid", an_average_comes_with_a_note_on_the_web_app)
case(266, "appf moves a field left or right in one view, as dragging its header does",
     a_field_moves_in_one_view)
case(267, "appf sets the width of a column in one view and refuses less than 50 pixels",
     a_field_gets_a_width_in_one_view)
case(268, "appf wraps the text of a field and keeps it hidden or shown", a_field_wraps_and_stays_hidden)
case(269, "appf lists the rows of a view with its fields in the order set by db field move",
     the_rows_of_a_view_follow_its_field_order)


def web_request(page, method, path, body=None):
    """Sends a request with a method the web app uses, signed in as the test user. Returns the answer."""
    server = page.appf.server
    account = {"email": server.email, "password": server.password}
    token = server.request("/gotrue/token?grant_type=password", account)["access_token"]
    return server.request(path, body, token, method)


def spaces(page):
    return {space["name"]: space for space in json.loads(page.appf.run("--json", "space", "list"))}


def space_visibility(page, space):
    path = f"/api/workspace/{workspace_id(page)}/spaces/{space}/permission"
    return web_request(page, "GET", path)["data"]["permission"]["visibility"]


def trashed(page):
    return [view["view_id"] for view in json.loads(page.appf.run("--json", "trash", "list"))["views"]]


def a_space_is_created_public_or_private_with_its_icon(page):
    team = page.appf.run("space", "create", "TC-270 team", "--icon", "map_travel/airplane", "--color", "orange")
    alone = page.appf.run("space", "create", "TC-270 alone", "--private")
    found = spaces(page)
    same((found["TC-270 team"]["view_id"], found["TC-270 alone"]["view_id"]), (team, alone))
    same(found["TC-270 team"]["extra"]["space_icon"], "map_travel/airplane")
    same(found["TC-270 team"]["extra"]["space_icon_color"], "0xFFFF8933")
    same((space_visibility(page, team), space_visibility(page, alone)), ("public", "private"))
    shown = page.appf.run("space", "list")
    need("map_travel/airplane orange" in shown and "private" in shown, f"not shown: {shown}")
    for space in team, alone:
        page.appf.run("space", "delete", space, "--yes")


def a_space_is_duplicated_with_its_pages_icon_and_access(page):
    space = page.appf.run("space", "create", "TC-271 base", "--icon", "map_travel/airplane", "--private")
    page.appf.create(space, "TC-271 inside")
    copy = page.appf.run("space", "duplicate", "TC-271 base")
    found = spaces(page)
    same(found["TC-271 base (Copy)"]["view_id"], copy)
    same(found["TC-271 base (Copy)"]["extra"]["space_icon"], "map_travel/airplane")
    same(space_visibility(page, copy), "private")
    need("TC-271 inside" in page.appf.run("ls", copy), "the page was not copied")
    for gone in space, copy:
        page.appf.run("space", "delete", gone, "--yes")


def a_space_goes_to_the_trash_with_its_pages_after_a_yes(page):
    space = page.appf.run("space", "create", "TC-272 old")
    inside = page.appf.create(space, "TC-272 inside")
    page.appf.refuses("space", "delete", space, because="--yes")
    same(spaces(page)["TC-272 old"]["view_id"], space)
    page.appf.run("space", "delete", "TC-272 old", "--yes")
    need("TC-272 old" not in spaces(page), "the space is still in the sidebar")
    need(space in trashed(page), "the space is not in the trash")
    page.appf.run("page", "restore", space)
    need(inside in page.appf.run("ls", space), "the page did not come back with the space")
    page.appf.run("space", "delete", space, "--yes")


def a_space_is_made_private_after_a_yes_and_public_again(page):
    space = page.appf.run("space", "create", "TC-273 room")
    page.appf.refuses("space", "access", space, "private", because="--yes")
    same(space_visibility(page, space), "public")
    page.appf.run("space", "access", "TC-273 room", "private", "--yes")
    same(space_visibility(page, space), "private")
    same(spaces(page)["TC-273 room"]["is_private"], True)
    page.appf.run("space", "access", space, "public")
    same(space_visibility(page, space), "public")
    page.appf.run("space", "delete", space, "--yes")


def a_space_of_the_web_app_is_read_and_deleted(page):
    permission = {"visibility": "private", "owner_access_level": 50, "member_default_access_level": 30,
                  "everyone_else_access_level": None, "invite_policy": "owners_only",
                  "sidebar_edit_policy": "owners_only", "invite_link_enabled": False,
                  "security": {"disable_guests": False, "disable_public_links": False, "disable_export": False}}
    body = {"name": "TC-274 web", "space_icon": "", "space_icon_color": "", "permission": permission}
    space = as_the_web_app(page, f"/api/workspace/{workspace_id(page)}/spaces", body)["view_id"]
    line = next(line for line in page.appf.run("space", "list").splitlines() if "TC-274 web" in line)
    need(space in line and "private" in line, f"not read as the web app made it: {line}")
    page.appf.run("space", "access", space, "public")
    same(space_visibility(page, space), "public")
    page.appf.run("space", "delete", "TC-274 web", "--yes")
    need(space in trashed(page), "the space is not in the trash")


def wrong_space_commands_are_refused(page):
    page.appf.refuses("space", "create", " ", because="cannot be empty")
    page.appf.refuses("space", "create", "TC-275", "--icon", "airplane", because="airplane")
    page.appf.refuses("space", "create", "TC-275", "--color", "red", because="--icon")
    for command in (["delete", page.id, "--yes"], ["duplicate", page.id], ["access", page.id, "public"]):
        page.appf.refuses("space", *command, because="not a space")
    need("TC-275" not in spaces(page), "a space was made")


def profile(page):
    return web_request(page, "GET", f"/api/workspace/{workspace_id(page)}/workspace-profile")["data"]


def the_profile_changes_and_the_rest_stays(page):
    before = profile(page)
    try:
        page.appf.run("profile", "set", "--name", "TC-276 person", "--about", "I *test*", "--banner", "blue")
        page.appf.run("profile", "set", "--banner", "light-green")
        now = profile(page)
        same((now["name"], now["description"], now["cover_image_url"]),
             ("TC-276 person", "I *test*", "image://color-image?color=0xffe9f5d7"))
        shown = page.appf.run("profile")
        for line in ("TC-276 person", "I *test*", "light-green"):
            need(line in shown, f"{line} is not shown: {shown}")
        page.appf.run("profile", "set", "--about", "")
        same((profile(page)["description"], profile(page)["name"]), (None, "TC-276 person"))
        page.appf.refuses("profile", "set", "--name", " ", because="cannot be empty")
    finally:
        restore = {key: before[key] for key in
                   ("name", "avatar_url", "cover_image_url", "custom_image_url", "description")}
        web_request(page, "PUT", f"/api/workspace/{workspace_id(page)}/update-member-profile", restore)


def a_profile_of_the_web_app_is_read(page):
    before = profile(page)
    path = f"/api/workspace/{workspace_id(page)}/update-member-profile"
    try:
        web_request(page, "PUT", path, {"name": "TC-277 web", "description": "From the web",
                                        "cover_image_url": "image://asset-image?path=assets/images/profile_banner/banner_pink.png"})
        shown = page.appf.run("profile")
        for line in ("display name: TC-277 web", "about me:     From the web", "banner:       pink"):
            need(line in shown, f"{line} is not shown: {shown}")
        page.appf.run("profile", "set", "--about", "Changed")
        same((profile(page)["name"], profile(page)["cover_image_url"]),
             ("TC-277 web", "image://asset-image?path=assets/images/profile_banner/banner_pink.png"))
    finally:
        restore = {key: before[key] for key in
                   ("name", "avatar_url", "cover_image_url", "custom_image_url", "description")}
        web_request(page, "PUT", path, restore)


def favorites_by_id(page):
    return {view["view_id"]: view for view in json.loads(page.appf.run("--json", "page", "favorites"))}


def a_row_is_added_to_the_favorites_and_taken_out(page):
    shop = page.sibling("TC-278 shop", "grid")
    row = json.loads(page.appf.run("--json", "db", "row", "add", shop, "--cell", "Name=Lime"))["id"]
    page.appf.run("doc", "append", f"row:{row}", "sour")
    shown = page.appf.run("--json", "db", "row", "favorite", shop, row)
    view = json.loads(shown)["view_id"]
    listed = favorites_by_id(page)[view]
    same((listed["name"], listed["is_pinned"]), ("Lime", True))
    same(listed["extra"]["row_document"]["source"]["row_id"], row)
    need("Lime" in page.appf.run("page", "favorites"), "the row is not listed by its name")
    same(page.appf.run("doc", "get", view), "sour")
    page.appf.run("db", "row", "favorite", shop, row, "--remove")
    need(view not in favorites_by_id(page), "the row is still a favorite")
    other = json.loads(page.appf.run("--json", "db", "row", "add", shop, "--cell", "Name=Kiwi"))["id"]
    page.appf.refuses("db", "row", "favorite", shop, other, "--remove", because="not in the favorites")
    page.appf.refuses("db", "row", "favorite", shop, "a0000009-0000-4000-8000-000000000009",
                      because="was not found")


def a_row_starred_in_the_web_app_is_listed_and_taken_out(page):
    shop = page.sibling("TC-279 shop", "grid")
    row = json.loads(page.appf.run("--json", "db", "row", "add", shop, "--cell", "Name=Plum"))["id"]
    workspace = workspace_id(page)
    database = json.loads(page.appf.run("--json", "page", "info", shop))["extra"]["database_id"]
    view = row_page_id(row)
    as_the_web_app(page, f"/api/workspace/{workspace}/orphaned-view",
                   {"document_id": view, "row_document_source": {
                       "database_id": database, "database_view_id": shop, "row_id": row}})
    as_the_web_app(page, f"/api/workspace/{workspace}/page-view/{view}/update-name", {"name": "Plum"})
    as_the_web_app(page, f"/api/workspace/{workspace}/page-view/{view}/favorite",
                   {"is_favorite": True, "is_pinned": True})
    same(favorites_by_id(page)[view]["name"], "Plum")
    page.appf.run("db", "row", "favorite", shop, row, "--remove")
    need(view not in favorites_by_id(page), "the row is still a favorite")


def row_page_id(row):
    return str(uuid.uuid5(uuid.UUID(row), "document_id"))


case(270, "appf creates a public space with an icon and colour, and a private space, as Create new space does",
     a_space_is_created_public_or_private_with_its_icon)
case(271, "appf duplicates a space with its pages, its icon and its access",
     a_space_is_duplicated_with_its_pages_icon_and_access)
case(272, "appf moves a space with its pages to the trash only after a yes, and page restore brings it back",
     a_space_goes_to_the_trash_with_its_pages_after_a_yes)
case(273, "appf makes a space private only after a yes, and public again",
     a_space_is_made_private_after_a_yes_and_public_again)
case(274, "appf reads a private space that the web app made, changes its access and deletes it",
     a_space_of_the_web_app_is_read_and_deleted)
case(275, "appf refuses a space without a name, a wrong icon, and a page where a space is meant",
     wrong_space_commands_are_refused)
case(276, "appf changes the display name, About me and banner of the profile and keeps the rest",
     the_profile_changes_and_the_rest_stays)
case(277, "appf reads a profile that the web app wrote and keeps it when it changes one part",
     a_profile_of_the_web_app_is_read)
case(278, "appf adds a row to the Favorites under its name, as the star of an open row does, and takes it out",
     a_row_is_added_to_the_favorites_and_taken_out)
case(279, "appf lists a row starred in the web app and takes it out of the Favorites",
     a_row_starred_in_the_web_app_is_listed_and_taken_out)


case(280, "appf imports an HTML file as a page named after it, as Import > HTML does",
     an_html_file_becomes_a_page_named_after_it)
case(281, "appf imports a Word file as a page, with the title given, as Import > Word does",
     a_word_file_becomes_a_page_with_the_title_given)
case(282, "appf imports a PDF file as a page with its text, as Import > PDF does",
     a_pdf_that_appf_exported_comes_back_as_a_page)
case(283, "appf imports a Notion export as pages with their subpages, as Import > Notion does",
     a_notion_export_becomes_pages_with_their_subpages)
case(284, "appf imports a Confluence space export as pages, as Import > Confluence does",
     a_confluence_export_becomes_pages)
case(285, "appf refuses an import that does not fit, and says why the server refused one",
     imports_that_do_not_fit_are_refused_and_make_nothing)
case(286, "appf uploads a large Notion export in parts", a_large_notion_export_goes_up_in_parts)


def a_text_file_becomes_a_page_read_as_markdown(page):
    path = page.appf.file("Week.txt", "# Week\n\n- milk\n- **bread**\n\n> buy early\n")
    view = page.appf.run("import", page.id, path).split()[0]
    same(json.loads(page.appf.run("--json", "page", "info", view))["name"], "Week")
    same(page.appf.run("doc", "get", view), "# Week\n\n- milk\n- **bread**\n\n> buy early")
    page.appf.refuses("import", page.id, page.appf.file("Week.rtf", "{\\rtf1 hi}"),
                      because="not a Markdown or text file")
    same([child["name"] for child in json.loads(page.appf.run("--json", "ls", page.id))], ["Week"])


def stored_cells(shop, row):
    return json.loads(shop.appf.run("--json", "db", "row", "get", shop.id, row))["cells"]


def a_field_is_cleared_in_every_row_after_a_yes(page):
    shop = Shop(page)
    shop.appf.refuses("db", "field", "clear", shop.id, "Price", because="--yes")
    same((shop.values("Price")["Apple"], shop.values("Price")["Pear"]), ("2", "10"))
    shown = shop.run("field", "clear", shop.id, "price", "--yes")
    need("3 row(s)" in shown, f"not every cell was emptied: {shown}")
    need(not any(shop.values("Price").values()), f"a price is left: {shop.values('Price')}")
    need(stored_cells(shop, shop.ids["Apple"])["Due"], "another cell of the row was emptied")
    need("Price" in shop.run("fields", shop.id), "the field is gone")
    shop.run("field", "clear", shop.id, "Name", "--yes")
    names = [row["cells"]["Name"] for row in shop.rows()]
    need(len(names) == 3 and not any(names), f"a name is left: {names}")


def a_field_is_added_next_to_another_in_every_view(page):
    shop = Shop(page)
    add_view(shop, "grid", "Second")
    second = tab_ids(shop)["Second"]
    shop.run("field", "add", shop.id, "Notes", "--before", "Due")
    shop.run("field", "add", shop.id, "Amount", "--type", "number", "--after", "Name")
    for view in (None, second):
        _, order = view_columns(shop, view)
        same(order[:2], ["Name", "Amount"])
        same(order.index("Notes") + 1, order.index("Due"))
    shop.appf.refuses("db", "field", "add", shop.id, "Lost", "--after", "Nothing", because="No field")
    names = view_columns(shop)[1]
    need("Lost" not in names, f"a field was added: {names}")


def the_avatar_and_banner_change_and_the_rest_stays(page):
    before = profile(page)
    workspace = workspace_id(page)
    try:
        page.appf.run("profile", "set", "--name", "TC-293 person", "--about", "Stays")
        page.appf.run("profile", "set", "--avatar", "🦊")
        same((profile(page)["avatar_url"], profile(page)["name"]), ("🦊", "TC-293 person"))
        page.appf.run("profile", "set", "--avatar-file", page.appf.file("me.png", PHOTO),
                      "--banner-file", page.appf.file("wide.png", PHOTO + b" wide"))
        now = profile(page)
        stored = f"/api/file_storage/{workspace}/v1/blob/{workspace}/"
        need(stored in now["avatar_url"] and stored in now["cover_image_url"], f"not uploaded: {now}")
        same(now["custom_image_url"], now["cover_image_url"])
        same((now["name"], now["description"]), ("TC-293 person", "Stays"))
        page.appf.run("file", "download", now["avatar_url"], "-o", "avatar.png")
        with open(os.path.join(page.appf.folder, "avatar.png"), "rb") as saved:
            same(saved.read(), PHOTO)
        page.appf.refuses("profile", "set", "--avatar", "fox", because="not an emoji")
        page.appf.refuses("profile", "set", "--avatar-file", page.appf.file("me.txt", "text"),
                          because="not an image")
        same(profile(page)["avatar_url"], now["avatar_url"])
    finally:
        restore = {key: before[key] for key in
                   ("name", "avatar_url", "cover_image_url", "custom_image_url", "description")}
        web_request(page, "PUT", f"/api/workspace/{workspace}/update-member-profile", restore)


def an_avatar_the_web_app_chose_is_read_and_kept(page):
    before = profile(page)
    path = f"/api/workspace/{workspace_id(page)}/update-member-profile"
    try:
        web_request(page, "PUT", path, {"name": "TC-294 web", "avatar_url": "🐙",
                                        "cover_image_url": "image://asset-image?path=assets/images/profile_banner/banner_blue.png"})
        need("avatar:       🐙" in page.appf.run("profile"), page.appf.run("profile"))
        page.appf.run("profile", "set", "--banner", "pink")
        same((profile(page)["avatar_url"], profile(page)["name"]), ("🐙", "TC-294 web"))
    finally:
        restore = {key: before[key] for key in
                   ("name", "avatar_url", "cover_image_url", "custom_image_url", "description")}
        web_request(page, "PUT", path, restore)


def found_notes(page, text):
    """The notes `appf note search` finds. The server may take a minute to reach its search service."""
    for _ in range(30):
        result = page.appf.start(("--json", "note", "search", text))
        if result.returncode == 0:
            return {note["id"] for note in json.loads(result.stdout)}
        need("search service" in result.stderr, f"note search: {result.stderr.strip()}")
        time.sleep(3)
    raise Broken("the server did not reach its search service")


def quick_notes_are_searched_as_the_panel_does(page):
    mine = page.appf.run("note", "add", "--content=TC-295 cherry jam")
    body = {"data": [{"type": "paragraph", "delta": [{"insert": "TC-295 cherry pie"}], "children": []}]}
    web = as_the_web_app(page, f"/api/workspace/{workspace_id(page)}/quick-note", body)["id"]
    other = page.appf.run("note", "add", "--content=TC-295 plum")
    same(found_notes(page, "TC-295 cherry"), {mine, web})
    same(found_notes(page, "jam"), {mine})
    same(found_notes(page, "TC-295 CHERRY"), set())
    need("TC-295 plum" in page.appf.run("note", "search", "plum"), "not listed with its title")
    page.appf.refuses("note", "search", " ", because="note list")
    for note in mine, web, other:
        page.appf.run("note", "rm", note, "--yes")


case(290, "appf imports a .txt file as a page read as Markdown, as Import > Text & Markdown does",
     a_text_file_becomes_a_page_read_as_markdown)
case(291, "appf empties every cell of a field only after a yes, as Clear cells does; the field stays",
     a_field_is_cleared_in_every_row_after_a_yes)
case(292, "appf adds a field left or right of another in every view, as Insert left and Insert right do",
     a_field_is_added_next_to_another_in_every_view)
case(293, "appf sets the avatar to an emoji or an uploaded image and uploads a banner, keeping the rest",
     the_avatar_and_banner_change_and_the_rest_stays)
case(294, "appf reads an emoji avatar that the web app chose and keeps it when it changes the banner",
     an_avatar_the_web_app_chose_is_read_and_kept)
case(295, "appf searches the quick notes by their text, as the search of the quick notes panel does",
     quick_notes_are_searched_as_the_panel_does)


# Group a grid, list, gallery or timeline; a random icon; a row cover from a media cell and its
# position; rename and delete a board column; the namespace and homepage of the published site.


def grouping(shop, view):
    found = view_json(shop, "group", view)
    return found["field"], [(group["name"], group["visible"]) for group in found["groups"]]


def a_grid_is_grouped_by_a_field_and_by_a_date(page):
    shop = Shop(page)
    same(grouping(shop, shop.id), (None, []))
    shop.run("view", "group", shop.id, "--by", "Paid", "--hide", "Unchecked")
    same(grouping(shop, shop.id), ("Paid", [("Checked", True), ("Unchecked", False)]))
    same(view_json(shop, "group", shop.id)["hide_empty_groups"], True)
    shop.run("view", "group", shop.id, "--by", "Due", "--date-groups", "month", "--show-empty")
    found = view_json(shop, "group", shop.id)
    same((found["field"], found["date_groups"], found["hide_empty_groups"]), ("Due", "month", False))
    shop.run("view", "group", shop.id, "--none")
    same(grouping(shop, shop.id), (None, []))


def a_list_a_gallery_and_a_timeline_are_grouped(page):
    shop = Shop(page)
    shop.add_field("Kind", "select")
    shop.run("field", "option", "add", shop.id, "Kind", "Fruit", "Nut")
    for layout in "list", "gallery", "timeline":
        view = add_view(shop, layout).split()[0]
        shop.run("view", "group", view, "--by", "Kind", "--hide", "nut")
        same(grouping(shop, view), ("Kind", [("No Kind", True), ("Fruit", True), ("Nut", False)]))
    view = add_view(shop, "list", "By price").split()[0]
    shop.run("view", "group", view, "--by", "Price")
    names = [name for name, _ in grouping(shop, view)[1]]
    same((len(names), names[0]), (13, "No Price"))


def a_grouping_that_does_not_fit_is_refused(page):
    shop = Shop(page)
    board = add_view(shop, "board").split()[0]
    shop.add_field("Tasks", "checklist")
    shop.appf.refuses("db", "view", "group", board, "--none", because="always grouped")
    shop.appf.refuses("db", "view", "group", shop.id, "--by", "Tasks", because="Tasks")
    shop.run("view", "group", shop.id, "--by", "Paid")
    shop.appf.refuses("db", "view", "group", shop.id, "--date-groups", "week", because="date")
    calendar = add_view(shop, "calendar").split()[0]
    shop.appf.refuses("db", "view", "group", calendar, "--by", "Paid", because="not a board")
    same(grouping(shop, shop.id)[0], "Paid")


def a_page_gets_a_random_emoji_or_icon(page):
    page.appf.run("page", "icon", page.id, "--random")
    kind, value = icon(page)
    same(kind, 0)
    need(value and len(value) <= 2, f"not one emoji: {value!r}")
    result = page.appf.start(["page", "icon", page.id, "--random", "icon"])
    if result.returncode != 0:
        need("list of icons" in result.stderr, f"refused for another reason: {result.stderr.strip()}")
        same(icon(page), (kind, value))
        return
    kind, value = icon(page)
    same(kind, 2)
    chosen = json.loads(value)
    need(chosen.get("groupName") and chosen.get("iconName"), f"no icon: {chosen}")
    need(chosen.get("color", "").startswith("0xFF"), f"no colour: {chosen}")


def a_row_takes_its_cover_from_a_media_cell_and_moves_it(page):
    shop = Shop(page)
    shop.add_field("Photos", "media")
    apple = shop.ids["Apple"]
    shop.run("row", "set", shop.id, apple, "--cell", f"Photos={SITE}/apple.png,{SITE}/notes.pdf")
    shop.run("row", "cover", shop.id, apple, "--media", "Photos")
    same(row_look(shop, apple)[1], {"cover_type": 1, "data": f"{SITE}/apple.png", "offset": 0})
    shop.run("row", "cover", shop.id, apple, "--position", "100")
    same(row_look(shop, apple)[1], {"cover_type": 1, "data": f"{SITE}/apple.png", "offset": 1})
    need("position 100%" in shop.run("row", "get", shop.id, apple), "the position is not shown")
    shop.run("row", "cover", shop.id, apple, "--position", "25")
    same(row_look(shop, apple)[1]["offset"], -0.5)


def a_cover_from_media_or_a_position_that_does_not_fit_is_refused(page):
    shop = Shop(page)
    shop.add_field("Photos", "media")
    pear, plum = shop.ids["Pear"], shop.ids["Plum"]
    shop.run("row", "set", shop.id, pear, "--cell", f"Photos={SITE}/a.png,{SITE}/b.png")
    shop.appf.refuses("db", "row", "cover", shop.id, pear, "--media", "Photos", because="--name")
    shop.run("row", "cover", shop.id, pear, "--media", "Photos", "--name", "b.png")
    same(row_look(shop, pear)[1]["data"], f"{SITE}/b.png")
    shop.appf.refuses("db", "row", "cover", shop.id, plum, "--media", "Photos", because="image")
    shop.appf.refuses("db", "row", "cover", shop.id, plum, "--media", "Price", because="not a media field")
    shop.run("row", "cover", shop.id, plum, "green")
    shop.appf.refuses("db", "row", "cover", shop.id, plum, "--position", "50", because="image")
    shop.appf.refuses("db", "row", "cover", shop.id, pear, "--position", "120", because="from 0")
    same(row_look(shop, plum)[1]["cover_type"], 0)


def a_shop_board_by_kind(shop):
    board = add_view(shop, "board").split()[0]
    shop.add_field("Kind", "select")
    shop.run("field", "option", "add", shop.id, "Kind", "Fruit", "Nut")
    shop.run("row", "set", shop.id, shop.ids["Apple"], "--cell", "Kind=Fruit")
    shop.run("row", "set", shop.id, shop.ids["Pear"], "--cell", "Kind=Nut")
    shop.run("view", "group", board, "--by", "Kind")
    return board


def a_board_column_is_renamed(page):
    shop = Shop(page)
    board = a_shop_board_by_kind(shop)
    shop.run("view", "column", "rename", board, "fruit", "Berry")
    same(grouping(shop, board)[1], [("No Kind", True), ("Berry", True), ("Nut", True)])
    same(shop.values("Kind")["Apple"], "Berry")
    shop.appf.refuses("db", "view", "column", "rename", board, "No Kind", "Empty", because="no option")
    shop.appf.refuses("db", "view", "column", "rename", shop.id, "Nut", "Seed", because="not a board")


def a_board_column_is_deleted_with_its_cards(page):
    shop = Shop(page)
    board = a_shop_board_by_kind(shop)
    second = second_tab(shop)
    shop.run("filter", "add", second, "Kind is Fruit, Nut")
    shop.appf.refuses("db", "view", "column", "rm", board, "Nut", because="--yes")
    same(sorted(shop.names()), ["Apple", "Pear", "Plum"])
    shop.run("view", "column", "rm", board, "Nut", "--yes")
    same(sorted(shop.names()), ["Apple", "Plum"])
    same(grouping(shop, board)[1], [("No Kind", True), ("Fruit", True)])
    need("Nut" not in shop.run("fields", shop.id), "the option is left")
    need("Kind is Fruit" in shop.run("filter", "list", second), shop.run("filter", "list", second))
    shop.run("view", "group", board, "--by", "Paid")
    shop.run("view", "column", "rm", board, "Unchecked", "--yes")
    same(shop.names(), ["Apple"])
    same(grouping(shop, board)[1], [("Checked", True), ("Unchecked", True)])


def site_now(page):
    return json.loads(page.appf.run("--json", "site"))


def without_a_homepage_after(check):
    """The server does not give the first namespace, the workspace id, back once it changed, so
    the namespace stays; only the homepage is taken away again."""
    @functools.wraps(check)
    def checked(page):
        try:
            check(page)
        finally:
            page.appf.run("site", "homepage", "--remove")
    return checked


@without_a_homepage_after
def the_site_gets_a_namespace_and_a_homepage(page):
    name = f"tc-310-{uuid.uuid4().hex[:8]}"
    page.appf.run("site", "namespace", name)
    now = site_now(page)
    same((now["namespace"], now["url"]), (name, f"{page.appf.server.url}/{name}"))
    page.appf.run("page", "publish", page.id)
    page.appf.run("site", "homepage", page.id)
    same(site_now(page)["homepage"]["view_id"], page.id)
    need(page.id in page.appf.run("site"), page.appf.run("site"))
    page.appf.run("site", "homepage", "--remove")
    same(site_now(page)["homepage"], None)


@without_a_homepage_after
def a_namespace_or_a_homepage_that_does_not_fit_is_refused(page):
    before = site_now(page)["namespace"]
    page.appf.refuses("site", "namespace", "Bad Name", because="space")
    page.appf.refuses("site", "namespace", "a/b", because="/")
    other = page.sibling("Draft")
    page.appf.refuses("site", "homepage", other, because="not published")
    now = site_now(page)
    same((now["namespace"], now["homepage"]), (before, None))


case(300, "appf groups a grid by a field and a date, hides a group and takes the grouping away, as "
     "Settings > Group does", a_grid_is_grouped_by_a_field_and_by_a_date)
case(301, "appf groups a list, a gallery and a timeline, also by a number in ranges",
     a_list_a_gallery_and_a_timeline_are_grouped)
case(302, "appf refuses a grouping the web app does not offer and leaves the grouping as it was",
     a_grouping_that_does_not_fit_is_refused)
case(303, "appf gives a page a random emoji, or a random icon in a random colour when the server serves the "
     "web app's icons, as the Shuffle button does",
     a_page_gets_a_random_emoji_or_icon)
case(304, "appf makes an image of a media cell the cover of its row and moves it up or down, as Set as "
     "cover and Reposition do", a_row_takes_its_cover_from_a_media_cell_and_moves_it)
case(305, "appf refuses a cover from a media cell without one image, and a position without an image cover",
     a_cover_from_media_or_a_position_that_does_not_fit_is_refused)
case(306, "appf renames the column of a board, and so its option, as Rename in the column menu does",
     a_board_column_is_renamed)
case(307, "appf deletes a board column with the rows of its cards, its option and its filter value, as "
     "Delete in the column menu does", a_board_column_is_deleted_with_its_cards)
case(308, "appf changes the namespace of the published site and sets and removes its homepage, as Sites does",
     the_site_gets_a_namespace_and_a_homepage)
case(309, "appf refuses a namespace with a space or a slash and a homepage that is not published",
     a_namespace_or_a_homepage_that_does_not_fit_is_refused)


# Groups of the workspace, pages and spaces shared with a group, access requests.


def groups_now(page):
    return {group["name"]: group for group in json.loads(page.appf.run("--json", "groups", "list"))}


def group_members(page, group):
    return [person["email"] for person in json.loads(page.appf.run("--json", "groups", "members", group))]


def shared_groups(page, view_id):
    answer = json.loads(page.appf.run("--json", "page", "share", "list", view_id))
    return {group["name"]: group["access_level"] for group in answer["groups"]}


def a_group_is_created_renamed_and_deleted(page):
    page.appf.run("groups", "create", "TC-310 Team")
    group = groups_now(page)["TC-310 Team"]
    same((group["member_count"], group["source"]), (0, "manual"))
    page.appf.refuses("groups", "create", "TC-310 Team", because="already exists")
    page.appf.run("groups", "rename", "tc-310 team", "TC-310 Crew")
    same(groups_now(page)["TC-310 Crew"]["group_id"], group["group_id"])
    need("TC-310 Team" not in groups_now(page), groups_now(page))
    need("TC-310 Crew" in page.appf.run("groups", "list"), page.appf.run("groups", "list"))
    page.appf.refuses("groups", "delete", "TC-310 Crew", because="--yes")
    page.appf.run("groups", "delete", group["group_id"], "--yes")
    need("TC-310 Crew" not in groups_now(page), groups_now(page))


def a_member_joins_and_leaves_a_group(page):
    owner = page.appf.server.email
    page.appf.run("groups", "create", "TC-311 Team")
    try:
        page.appf.run("groups", "add", "TC-311 Team", owner)
        same(group_members(page, "TC-311 Team"), [owner])
        same(groups_now(page)["TC-311 Team"]["member_count"], 1)
        page.appf.refuses("groups", "add", "TC-311 Team", "nobody@example.com",
                          because="not a member of the workspace")
        page.appf.run("groups", "rm", "TC-311 Team", owner)
        same(group_members(page, "TC-311 Team"), [])
        page.appf.refuses("groups", "rm", "TC-311 Team", owner, because="not in group")
        page.appf.refuses("groups", "add", "TC-311 Nobody", owner, because="No group named")
    finally:
        page.appf.run("groups", "delete", "TC-311 Team", "--yes")


def a_page_is_shared_with_a_group(page):
    page.appf.run("groups", "create", "TC-312 Team")
    try:
        page.appf.run("groups", "add", "TC-312 Team", page.appf.server.email)
        page.appf.run("page", "share", "add", page.id, "--group", "TC-312 Team", "--access", "comment")
        same(shared_groups(page, page.id), {"TC-312 Team": 20})
        shown = page.appf.run("page", "share", "list", page.id)
        need("TC-312 Team" in shown and "can comment" in shown.split("GROUP", 1)[-1], shown)
        page.appf.run("page", "share", "add", page.id, "--group", "tc-312 team", "--access", "edit")
        same(shared_groups(page, page.id), {"TC-312 Team": 30})
        page.appf.refuses("page", "share", "rm", page.id, "--group", "TC-312 Team", because="--yes")
        page.appf.run("page", "share", "rm", page.id, "--group", "TC-312 Team", "--yes")
        same(shared_groups(page, page.id), {})
        page.appf.refuses("page", "share", "add", page.id, "--group", "TC-312 None",
                          because="No group named")
        page.appf.refuses("page", "share", "add", page.id, because="--group")
    finally:
        page.appf.run("groups", "delete", "TC-312 Team", "--yes")


def space_groups(page, space):
    return {group["name"]: (group["role"], group["access_level"])
            for group in json.loads(page.appf.run("--json", "space", "group", "list", space))}


def a_custom_space_gets_a_group(page):
    page.appf.run("groups", "create", "TC-313 Team")
    space = page.appf.run("space", "create", "TC-313 space")
    try:
        page.appf.refuses("space", "group", "add", space, "TC-313 Team", because="public access")
        page.appf.run("space", "access", space, "custom")
        page.appf.run("space", "group", "add", space, "TC-313 Team")
        same(space_groups(page, space), {"TC-313 Team": ("member", 30)})
        page.appf.refuses("space", "group", "add", space, "TC-313 Team", "--role", "owner",
                          because="--yes")
        page.appf.run("space", "group", "add", space, "TC-313 Team", "--role", "owner", "--yes")
        same(space_groups(page, space), {"TC-313 Team": ("owner", 50)})
        same(groups_now(page)["TC-313 Team"]["associated_space_count"], 1)
        page.appf.refuses("space", "group", "rm", space, "TC-313 Team", because="--yes")
        page.appf.run("space", "group", "rm", space, "TC-313 Team", "--yes")
        same(space_groups(page, space), {})
    finally:
        page.appf.run("space", "delete", space, "--yes")
        page.appf.run("groups", "delete", "TC-313 Team", "--yes")


def asks_for_access(reader, workspace, target):
    return json.loads(reader.run("--json", "-w", workspace, "access", "request", target))


def an_access_request_is_sent_listed_and_approved(page):
    reader, workspace = reader_of(page)
    locked = page.sibling("Locked")
    result = reader.start(["-w", workspace, "doc", "get", locked])
    need(result.returncode != 0, "the reader opens a page not shared with them")
    link = page.appf.run("page", "share", "link", locked)
    sent = asks_for_access(reader, workspace, link)
    same((sent["view_id"], sent["workspace_id"]), (locked, workspace))
    listed = [item for item in json.loads(page.appf.run("--json", "access", "list"))
              if item["view_id"] == locked]
    need(listed and listed[0]["metadata"]["requester_name"] == READER, listed)
    shown = page.appf.run("access", "list")
    need(locked in shown and READER in shown, shown)
    emailed = [link for link in page.appf.server.approve_links() if sent["request_id"] in link]
    need(emailed, "no email holds the Approve link")
    answer = json.loads(page.appf.run("--json", "access", "approve", emailed[0]))
    same((answer["email"], answer["view_id"]), (READER, locked))
    reader.run("-w", workspace, "doc", "get", locked)
    viewers = {item["email"]: item["access_level"] for item in shared_with_page(page, locked)}
    same(viewers.get(READER), 10)
    page.appf.refuses("access", "approve", sent["request_id"], because="already approved")


def shared_with_page(page, view_id):
    return json.loads(page.appf.run("--json", "page", "share", "list", view_id))["shared_with"]


def an_access_request_that_does_not_fit_is_refused(page):
    reader, workspace = reader_of(page)
    locked = page.sibling("Locked")
    reader.refuses("-w", workspace, "access", "request", "General/Locked", because="neither a view id")
    sent = asks_for_access(reader, workspace, locked)
    reader.refuses("-w", workspace, "access", "request", locked, because="existing access request")
    reader.refuses("-w", workspace, "access", "approve", sent["request_id"], because="only workspace owner")
    page.appf.refuses("access", "approve", "https://example.com/app/approve-request",
                      because="neither a request id")
    page.appf.run("access", "approve", f"{page.appf.server.url}/app/approve-request?request_id={sent['request_id']}")


case(310, "appf creates, renames and deletes a group of the workspace, as Settings > People > Groups does",
     a_group_is_created_renamed_and_deleted)
case(311, "appf adds a member to a group and takes them out, and refuses someone who is not a member",
     a_member_joins_and_leaves_a_group)
case(312, "appf shares a page with a group, changes its access and takes it away, as the Share tab does",
     a_page_is_shared_with_a_group)
case(313, "appf gives a group a role in a space with custom access and takes it away, as Manage Space "
     "does, and refuses a public space", a_custom_space_gets_a_group)
case(314, "appf asks for access to a page, lists the request for the owner and approves it from the "
     "link of the email, as Request access and the approve page do",
     an_access_request_is_sent_listed_and_approved)
case(315, "appf refuses a request that is not a page, a second request, and an approval by someone who "
     "is not the owner", an_access_request_that_does_not_fit_is_refused)


# Custom access of a space.


def space_permission(page, space):
    path = f"/api/workspace/{workspace_id(page)}/spaces/{space}/permission"
    permission = web_request(page, "GET", path)["data"]["permission"]
    return (permission["visibility"], permission["member_default_access_level"],
            permission["everyone_else_access_level"])


def a_space_is_made_custom_with_its_levels_and_gets_a_group(page):
    space = page.appf.run("space", "create", "TC-320 room")
    page.appf.run("groups", "create", "TC-320 Team")
    try:
        page.appf.run("space", "access", space, "custom")
        same(space_permission(page, space), ("custom", 30, 10))
        page.appf.run("space", "group", "add", space, "TC-320 Team")
        same(space_groups(page, space), {"TC-320 Team": ("member", 30)})
        page.appf.run("space", "access", space, "custom", "--members", "comment", "--others", "none")
        same(space_permission(page, space), ("custom", 20, None))
        page.appf.refuses("space", "access", space, "custom", "--others", "full", because="--yes")
        page.appf.refuses("space", "access", space, "public", "--others", "view", because="custom space")
        page.appf.run("space", "access", space, "public", "--members", "view")
        same(space_permission(page, space), ("public", 10, None))
        line = next(line for line in page.appf.run("space", "list").splitlines() if space in line)
        need(" public " in line, line)
    finally:
        page.appf.run("space", "delete", space, "--yes")
        page.appf.run("groups", "delete", "TC-320 Team", "--yes")


def a_custom_space_is_created_and_one_of_the_web_app_is_read(page):
    space = page.appf.run("space", "create", "TC-321 mine", "--custom", "--others", "comment")
    same(space_permission(page, space), ("custom", 30, 20))
    permission = {"visibility": "custom", "owner_access_level": 50, "member_default_access_level": 10,
                  "everyone_else_access_level": None, "invite_policy": "owners_only",
                  "sidebar_edit_policy": "owners_only", "invite_link_enabled": False,
                  "security": {"disable_guests": False, "disable_public_links": False, "disable_export": False}}
    body = {"name": "TC-321 web", "space_icon": "", "space_icon_color": "", "permission": permission}
    web = as_the_web_app(page, f"/api/workspace/{workspace_id(page)}/spaces", body)["view_id"]
    try:
        listed = {item["view_id"]: item["permission"] for item in json.loads(page.appf.run("--json", "space", "list"))}
        same((listed[space]["visibility"], listed[web]["everyone_else_access_level"]), ("custom", None))
        lines = [line for line in page.appf.run("space", "list").splitlines() if web in line or space in line]
        need(len(lines) == 2 and all(" custom " in line for line in lines), lines)
        shown = page.appf.run("space", "access", web, "custom")
        need("members can view, everyone else no access" in shown, shown)
    finally:
        for gone in space, web:
            page.appf.run("space", "delete", gone, "--yes")


case(320, "appf makes a space custom, as Manage Space does, gives it a group, changes the levels of its "
     "members and everyone else, and makes it public again", a_space_is_made_custom_with_its_levels_and_gets_a_group)
case(321, "appf creates a custom space as Create space does, and reads a custom space of the web app",
     a_custom_space_is_created_and_one_of_the_web_app_is_read)


# Number groups in ranges or by exact value.


def number_groups_of(shop, view, *change):
    found = view_json(shop, "group", view, *change) if change else view_json(shop, "group", view)
    return found["number_groups"], [(group["id"], group["visible"]) for group in found["groups"]]


def numbers_are_grouped_in_ranges_and_by_exact_value(page):
    shop = Shop(page)
    price = next(field["id"] for field in json.loads(shop.appf.run("--json", "db", "fields", shop.id))
                 if field["name"] == "Price")
    shop.run("view", "group", shop.id, "--by", "Price", "--range", "-10", "50", "25")
    settings, groups = number_groups_of(shop, shop.id)
    same(settings, {"by": "range", "start": "-10", "end": "50", "interval": "25", "order": "ascending"})
    same([group for group, _ in groups], [price, "number_below_-10", "number_interval_-10_15",
                                          "number_interval_15_40", "number_interval_closed_40_50", "number_above_50"])
    shop.run("view", "group", shop.id, "--hide", "15–<40", "--descending")
    settings, groups = number_groups_of(shop, shop.id)
    same(settings["order"], "descending")
    same(groups[1:3], [("number_above_50", True), ("number_interval_closed_40_50", True)])
    same(dict(groups)["number_interval_15_40"], False)
    shop.run("view", "group", shop.id, "--exact-values", "--ascending")
    settings, groups = number_groups_of(shop, shop.id)
    same(settings, {"by": "exact value", "order": "ascending"})
    same(groups, [(price, True), ("number_value_2", True), ("number_value_10", True)])
    shown = shop.run("view", "group", shop.id, "--range", "0", "0.7", "0.1")
    need("in ranges of 0.1 from 0 to 0.7" in shown and "0.6–0.7" in shown, shown)


def number_ranges_the_web_app_refuses_are_refused(page):
    shop = Shop(page)
    shop.run("view", "group", shop.id, "--by", "Price")
    shop.appf.refuses("db", "view", "group", shop.id, "--range", "10", "0", "5", because="greater than the start")
    shop.appf.refuses("db", "view", "group", shop.id, "--range", "0", "10", "0", because="greater than zero")
    shop.appf.refuses("db", "view", "group", shop.id, "--range", "0", "1000", "0.5", because="at most 1000")
    same(number_groups_of(shop, shop.id)[0]["interval"], "10")
    shop.run("view", "group", shop.id, "--by", "Paid")
    shop.appf.refuses("db", "view", "group", shop.id, "--exact-values", because="not grouped by a number")


case(322, "appf groups a number in ranges with a start, end and interval, sorts the groups the other way "
     "and groups by exact value, as Group numbers by and Sort groups do",
     numbers_are_grouped_in_ranges_and_by_exact_value)
case(323, "appf refuses number ranges that the web app refuses, and number settings on another field",
     number_ranges_the_web_app_refuses_are_refused)


# Remove the avatar; the banner goes back to its Default wallpaper.


def the_avatar_is_removed_and_the_banner_goes_back_to_default(page):
    before = profile(page)
    path = f"/api/workspace/{workspace_id(page)}/update-member-profile"
    try:
        page.appf.run("profile", "set", "--avatar", "🦊", "--banner-url", "https://example.com/wide.png")
        shown = page.appf.run("profile", "set", "--remove-avatar")
        need("avatar:       -" in shown, shown)
        same((profile(page)["avatar_url"], profile(page)["custom_image_url"]), (None, "https://example.com/wide.png"))
        page.appf.refuses("profile", "set", "--remove-avatar", "--avatar", "🦊", because="cannot be used with")
        page.appf.run("profile", "set", "--banner", "purple")
        same(profile(page)["cover_image_url"], "image://asset-image?path=assets/images/profile_banner/banner_purple.png")
        page.appf.run("profile", "set", "--avatar", "🐙")
        web_request(page, "PUT", path, {"name": before["name"],
                                        "cover_image_url": profile(page)["cover_image_url"]})
        need("avatar:       -" in page.appf.run("profile"), page.appf.run("profile"))
    finally:
        restore = {key: before[key] for key in
                   ("name", "avatar_url", "cover_image_url", "custom_image_url", "description")}
        web_request(page, "PUT", path, restore)


case(324, "appf removes the avatar as Edit Avatar > Remove does, reads an avatar the web app removed, and "
     "puts the banner back to its Default wallpaper", the_avatar_is_removed_and_the_banner_goes_back_to_default)


# Set up dependencies of a timeline.


def a_timeline_sets_up_its_dependencies(page):
    shop = Shop(page)
    timeline = add_view(shop, "timeline").split()[0]
    shop.run("view", "dates", timeline, "--field", "Due")
    shop.run("view", "timeline", timeline, "--set-up-dependencies")
    found = view_json(shop, "timeline", timeline)
    same((found["dependency_field"], found["table_fields"], found["field_lists"]),
         ("Blocked by", ["Blocked by", "Blocking"], "blocked-by"))
    fields = {field["name"]: field for field in json.loads(shop.appf.run("--json", "db", "fields", shop.id))}
    blocked_by, blocking = fields["Blocked by"], fields["Blocking"]
    same((blocked_by["type_option"]["reciprocal_field_id"], blocking["type_option"]["reciprocal_field_id"]),
         (blocking["id"], blocked_by["id"]))
    same(blocked_by["type_option"]["is_two_way"], True)
    shop.run("row", "set", shop.id, shop.ids["Pear"], "--cell", "Blocked by=Apple")
    same(shop.values("Blocking")["Apple"]["row_ids"], [shop.ids["Pear"]])
    shop.appf.refuses("db", "view", "timeline", timeline, "--set-up-dependencies", "--no-dependencies",
                      because="cannot be used with")


case(325, "appf sets up the dependencies of a timeline as Set up dependencies does: two linked relation "
     "fields that draw the dependencies and show in the table", a_timeline_sets_up_its_dependencies)


# Row templates of a database.


def a_database_without_row_templates_refuses_one(page):
    shop = Shop(page)
    shown = shop.run("template", "list", shop.id)
    need("no row templates" in shown, shown)
    same(json.loads(shop.appf.run("--json", "db", "template", "list", shop.id))["templates"], [])
    before = len(shop.rows())
    shop.appf.refuses("db", "row", "add", shop.id, "--template", "Bug report", because="No row template")
    same(len(shop.rows()), before)


case(326, "appf lists the row templates of a database and refuses a template it does not have, adding no row",
     a_database_without_row_templates_refuses_one)


# Fixes of the group Documents: Markdown marks, dates and reminders, renaming.


def underscores_mark_italic_and_bold(page):
    page.append("One *star* and _under_ and __bold under__ in snake_case_name.")
    same(page.only_block().text, "One star and under and bold under in snake_case_name.")
    same(page.markdown().strip(), "One *star* and *under* and **bold under** in snake_case_name.")


case(330, "appf makes _text_ italic and __text__ bold, as the web app does, and keeps an underscore "
     "inside a word", underscores_mark_italic_and_bold)
case(331, "appf turns a Markdown + into a bulleted list", markdown("+ Plus", "bulleted_list", "Plus"))


def a_time_is_stored_with_an_offset(page):
    page.add("text", "A @[A](date:2026-12-15T08:00?reminder=atTimeOfEvent) end.")
    page.add("text", "C @[C](date:2026-12-15T08:02-05:00) end.")
    page.add("text", "D @[D](date:2026-12-15T13:03Z) end.")
    page.add("date", "E ", "--date", "2026-12-15T08:04+01:00")
    page.add("date", "F ", "--date", "2026-12-15T08:05")
    page.add("text", "G @[G](date:2026-12-15) end.")
    shown = page.markdown()
    stored = [line.split("(date:")[1].split(")")[0].split("?")[0] for line in shown.splitlines() if "(date:" in line]
    offset = stored[0][len("2026-12-15T08:00:00.000"):]
    need(len(offset) == 6 and offset[0] in "+-" and offset[3] == ":", f"no offset in {stored[0]}")
    same(stored, ["2026-12-15T08:00:00.000" + offset, "2026-12-15T08:02:00.000-05:00",
                  "2026-12-15T13:03:00.000Z", "2026-12-15T08:04:00.000+01:00",
                  "2026-12-15T08:05:00.000" + offset, "2026-12-15"])
    need("?reminder=atTimeOfEvent)" in shown, shown)


case(332, "appf stores the time of a date with the offset of the local time zone, as the web app's @ menu "
     "does, and keeps a Z or an offset as written", a_time_is_stored_with_an_offset)


def a_reminder_set_to_none_then_set_again(page):
    page.add("text", "Two @[x](date:2026-12-24T10:00?reminder=oneHourBefore) appf none.")
    block = page.only_block().id
    need("?reminder=oneHourBefore)" in page.markdown(), page.markdown())
    page.appf.run("doc", "set-text", page.id, block, "Two @[x](date:2026-12-24T10:00?reminder=none) appf none.")
    shown = page.markdown()
    need("](date:2026-12-24T10:00" in shown and "?reminder=" not in shown, shown)
    page.appf.run("doc", "set-text", page.id, block, "Two @[x](date:2026-12-24T10:00?reminder=atTimeOfEvent) again.")
    need("?reminder=atTimeOfEvent) again." in page.markdown(), page.markdown())


case(333, "appf sets the reminder of a date to none, and can then set a reminder on the same date again",
     a_reminder_set_to_none_then_set_again)


def a_rename_keeps_the_look(page):
    page.appf.run("page", "icon", page.id, "🚀")
    page.appf.run("page", "cover", page.id, "green")
    look_before = cover(page)
    page.appf.run("page", "rename", page.id, "Renamed once")
    page.appf.run("page", "rename", page.id, "Renamed twice")
    same((icon(page), cover(page)), ((0, "🚀"), look_before))
    same(json.loads(page.appf.run("--json", "page", "info", page.id))["name"], "Renamed twice")
    before = space_look(page)
    try:
        page.appf.run("page", "rename", SPACE, "TC-334 room")
        spaces = json.loads(page.appf.run("--json", "space", "list"))
        found = next(space["extra"] for space in spaces if space["name"] == "TC-334 room")
        same((found.get("space_icon"), found.get("space_icon_color")), before)
    finally:
        page.appf.run("page", "rename", "TC-334 room", SPACE)
    same(space_look(page), before)


case(334, "appf renames a page and a space and they keep their icon and cover, as the web app's title does",
     a_rename_keeps_the_look)


# Import, export and the network.


def a_folder_comes_in_name_order(page):
    for name in ("a", "b", "c"):
        page.appf.file(f"tc340-tree/{name}.md", "# Text\n\nOne line.\n")
    for folder in ("sub-a", "sub-b", "sub-c"):
        for name in ("x", "y", "z"):
            page.appf.file(f"tc340-tree/{folder}/{name}.md", "# Text\n\nOne line.\n")
    page.appf.run("import", page.id, "tc340-tree")
    shown = [line.strip().removeprefix("[page] ").rsplit("  (", 1)[0]
             for line in page.appf.run("tree", page.id).splitlines()[1:]]
    same(shown, ["tc340-tree", "a", "b", "c", "sub-a", "x", "y", "z", "sub-b", "x", "y", "z", "sub-c", "x", "y", "z"])


case(340, "appf imports a folder with its files in name order and the sub-folders after them, each in name "
     "order", a_folder_comes_in_name_order)


def a_leaf_page_goes_into_the_folder_a_slash_names(page):
    page.append("Leaf text.")
    folder = page.appf.folder
    shown = page.appf.run("export", page.id, "-o", "tc341-out/")
    need(os.path.isdir(os.path.join(folder, "tc341-out")), shown)
    need(not os.path.exists(os.path.join(folder, "tc341-out.md")), shown)
    written = os.listdir(os.path.join(folder, "tc341-out"))
    same(len(written), 1)
    with open(os.path.join(folder, "tc341-out", written[0]), encoding="utf-8") as file:
        need("Leaf text." in file.read(), written)
    with open(os.path.join(folder, "tc341-plain"), "w", encoding="utf-8") as file:
        file.write("old")
    page.appf.refuses("export", page.id, "-o", "tc341-plain/", because="not a folder")


case(341, "appf exports a page without sub-pages to -o out/ into the new folder out, and refuses out/ when "
     "out is a file", a_leaf_page_goes_into_the_folder_a_slash_names)


def the_access_list_is_read_right_after_each_change(page):
    page.appf.run("groups", "create", "TC-342 Team")
    try:
        page.appf.run("groups", "add", "TC-342 Team", page.appf.server.email)
        for access, shown in (("comment", "can comment"), ("edit", "can edit"), ("view", "can view")) * 2:
            page.appf.run("page", "share", "add", page.id, "--group", "TC-342 Team", "--access", access)
            listed = page.appf.run("page", "share", "list", page.id)
            need("TC-342 Team" in listed and shown in listed.split("GROUP", 1)[-1], listed)
    finally:
        page.appf.run("groups", "delete", "TC-342 Team", "--yes")


case(342, "appf reads the access of a page right after each change of a group's access, sending a read again "
     "while the server says it is busy (code 1079)", the_access_list_is_read_right_after_each_change)


def writers_at_the_same_time_lose_nothing(page):
    from concurrent.futures import ThreadPoolExecutor
    shop = Shop(page)
    apple = shop.ids["Apple"]
    for round_number in range(3):
        paid = str(round_number % 2 == 0).lower()
        cells = (f"Price={round_number + 5}", f"Name=Apple {round_number}", f"Paid={paid}")
        with ThreadPoolExecutor(len(cells)) as pool:
            results = list(pool.map(lambda cell: shop.appf.start(("db", "row", "set", shop.id, apple, "--cell", cell)),
                                    cells))
        for result in results:
            need(result.returncode == 0, result.stderr.strip())
        row = next(row for row in shop.rows() if row["id"] == apple)
        same((str(row["cells"]["Price"]), row["cells"]["Name"], str(row["cells"]["Paid"]).lower()),
             (str(round_number + 5), f"Apple {round_number}", paid))


case(343, "appf writes three cells of one row from three commands at the same time, and keeps every change",
     writers_at_the_same_time_lose_nothing)


def a_confluence_import_counts_its_items_every_time(page):
    export = page.appf.file("tc344-confluence.zip", zipped(CONFLUENCE_EXPORT))
    for number in range(3):
        target = page.appf.create(page.id, f"TC-344 import {number}")
        shown = page.appf.run("import", target, export, "--from", "confluence").splitlines()
        need(shown[0].endswith("  Release notes"), shown)
        same(shown[-1], "Confluence export imported: 2 of 2 items, 0 failed, 0 skipped")


case(344, "appf prints the item count of the server's report after each Confluence import, never 0 of 0 "
     "when pages were made", a_confluence_import_counts_its_items_every_time)


# Databases, quick notes and account: fixes of BUG-043, BUG-044, BUG-045 and BUG-049.


def a_new_note_is_changed_after_it_is_made(page):
    note = page.appf.run("note", "add", "--content=TC-350 list\n\n- milk")
    found = notes(page)[note]
    made, changed = (datetime.datetime.fromisoformat(found[key].replace("Z", "+00:00"))
                     for key in ("created_at", "last_updated_at"))
    need(changed > made,
         f"the web app deletes a note whose two times are equal: {found}")
    same(page.appf.run("note", "get", note), "TC-350 list\n\n- milk")
    page.appf.run("note", "rm", note, "--yes")


case(350, "appf note add makes the note empty and then writes its text, as the web app does, so the web "
     "app keeps it when it is opened and left", a_new_note_is_changed_after_it_is_made)


def a_field_goes_left_of_the_primary_field(page):
    shop = Shop(page)
    add_view(shop, "grid", "Second")
    second = tab_ids(shop)["Second"]
    shop.run("field", "move", shop.id, "Due", "--before", "Name")
    same(view_columns(shop)[1][:2], ["Due", "Name"])
    same(view_columns(shop, second)[1][0], "Name")
    header = shop.run("rows", shop.id, "--as-view").splitlines()[0].split()
    same(header[:3], ["ROW", "Due", "Name"])
    shop.run("field", "add", shop.id, "Early", "--before", "Due")
    same(view_columns(shop)[1][:3], ["Early", "Due", "Name"])
    shop.run("field", "move", shop.id, "Name", "--after", "Price")
    order = view_columns(shop)[1]
    same(order.index("Name"), order.index("Price") + 1)


case(351, "appf puts a field left of the primary field, as dragging a column or Insert left does, and "
     "reads the view in that order", a_field_goes_left_of_the_primary_field)


def an_account_without_a_date_format_reads_as_month_day_year(page):
    before = json.loads(page.appf.run("--json", "account"))["metadata"].get("date_format")
    try:
        as_the_web_app(page, "/api/user/update", {"metadata": {"date_format": None}})
        shown = page.appf.run("account")
        need("date format:   Month/Day/Year" in shown, shown)
    finally:
        as_the_web_app(page, "/api/user/update", {"metadata": {"date_format": before}})


case(352, "appf shows Month/Day/Year for an account with no date format, as the web app shows and uses it",
     an_account_without_a_date_format_reads_as_month_day_year)


def dependencies_set_up_twice_make_one_pair(page):
    shop = Shop(page)
    timeline = add_view(shop, "timeline").split()[0]
    shop.run("view", "dates", timeline, "--field", "Due")
    shop.run("view", "timeline", timeline, "--set-up-dependencies")
    shop.run("view", "timeline", timeline, "--set-up-dependencies")
    relations = [name for name in field_names(shop) if name in ("Blocked by", "Blocking")]
    same(sorted(relations), ["Blocked by", "Blocking"])
    found = view_json(shop, "timeline", timeline)
    same((found["dependency_field"], found["table_fields"]), ("Blocked by", ["Blocked by", "Blocking"]))
    shop.run("view", "timeline", timeline, "--no-dependencies")
    shop.run("view", "timeline", timeline, "--set-up-dependencies")
    same(sorted(name for name in field_names(shop) if name in ("Blocked by", "Blocking")),
         ["Blocked by", "Blocking"])
    found = view_json(shop, "timeline", timeline)
    same((found["dependency_field"], found["table_fields"]), ("Blocked by", ["Blocked by", "Blocking"]))


case(353, "appf sets up the dependencies of a timeline a second time with the Blocked by and Blocking "
     "fields it made before, and adds no second pair", dependencies_set_up_twice_make_one_pair)


def a_moved_block_keeps_its_id(page):
    page.append("One\n\nTwo\n\nThree\n\n- Parent\n  - Child A\n  - Child B")
    one, two, three, parent, child_a, child_b = page.blocks()
    page.appf.run("doc", "comment", "add", page.id, one.id, "Note on One")
    page.appf.run("doc", "set-text", page.id, three.id, f"Three, see @[One]({page.id}#{one.id})")
    link = page.appf.run("doc", "link", page.id, "--", one.id)
    ids = {block.id for block in page.blocks()}
    page.appf.run("doc", "move-block", page.id, "--after", three.id, "--", one.id)
    page.appf.run("doc", "move-block", page.id, "--into", two.id, "--", parent.id)
    moved = json.loads(page.appf.run("--json", "doc", "move-block", page.id, "--top", "--", one.id))
    same((moved["block_id"], moved["ids"]), (one.id, {one.id: one.id}))
    page.appf.run("doc", "move-block", page.id, "--bottom", "--", parent.id)
    page.appf.run("doc", "move-block", page.id, "--before", parent.id, "--", three.id)
    found = [(block.id, block.depth) for block in page.blocks()]
    same(found, [(one.id, 0), (two.id, 0), (three.id, 0), (parent.id, 0), (child_a.id, 1), (child_b.id, 1)])
    same({block.id for block in page.blocks()}, ids)
    same(page.appf.run("doc", "link", page.id, "--", one.id), link)
    need(f"({page.id}#{one.id})" in page.markdown(), page.markdown())
    threads = json.loads(page.appf.run("--json", "doc", "comment", "list", page.id))["threads"]
    same([(thread["block_id"], thread["quoted_text"]) for thread in threads], [(one.id, "One")])
    page.appf.run("doc", "set-text", page.id, child_a.id, "Child A again")
    same(page.blocks()[4].text, "Child A again")


case(360, "appf doc move-block keeps the ids of the moved block and the blocks inside it, so a link, a "
     "block mention and a comment still find it after --after, --into, --top, --bottom and --before",
     a_moved_block_keeps_its_id)


# CSV and export imports while the workspace changes: fix of BUG-050.


def imports_while_pages_are_made(page, command, count):
    """Runs `appf import` into `count` new pages, one after another, while another `appf` makes
    pages beside them. Returns, for each import, its page, its result and the pages under it."""
    import threading
    from concurrent.futures import ThreadPoolExecutor
    targets = [page.appf.create(page.id, f"target {number}") for number in range(count)]
    stop = threading.Event()

    def make_pages():
        number = 0
        while not stop.is_set():
            page.appf.start(("page", "create", page.id, f"beside {number}"))
            number += 1

    with ThreadPoolExecutor(1) as pool:
        maker = pool.submit(make_pages)
        try:
            results = [page.appf.start(("--json", "import", target, *command)) for target in targets]
        finally:
            stop.set()
        maker.result()
    return [(target, result, json.loads(page.appf.run("--json", "ls", target)))
            for target, result in zip(targets, results)]


def imports_beside_other_work(page, command, count):
    """The result of each import, and the pages under its page. `appf` may give up while the workspace
    never stops changing. The same import then has to work when the other pages are made."""
    for target, result, children in imports_while_pages_are_made(page, command, count):
        if gave_up_and_left_nothing(result, children):
            result = page.appf.start(("--json", "import", target, *command))
            children = json.loads(page.appf.run("--json", "ls", target))
        need(result.returncode == 0, result.stderr.strip())
        need("tries again" in result.stderr or not result.stderr.strip(), result.stderr)
        yield json.loads(result.stdout), children


def gave_up_and_left_nothing(result, children):
    """True when `appf` gave up: after its three tries, or when the server was still undoing the try before,
    which TC-478 checks. It must say why, and leave nothing under the page."""
    if result.returncode == 0:
        return False
    after_its_tries = "in 3 tries" in result.stderr and "Nothing of it was left under the page" in result.stderr
    need(after_its_tries or "restore is already in progress" in result.stderr, result.stderr.strip())
    same(children, [])
    return True


def a_csv_import_the_server_undoes_is_tried_again(page):
    fruit = page.appf.file("tc370.csv", FRUIT)
    for answer, children in imports_beside_other_work(page, (fruit,), 6):
        same([(child["view_id"], child["name"]) for child in children],
             [(answer["page_view_id"], "tc370")])
        same(len(json.loads(page.appf.run("--json", "db", "rows", answer["view_id"]))), 2)


case(370, "appf imports a CSV file while pages are made beside it, trying again when the server undoes "
     "the import because the workspace changed, and makes one grid each time, or gives up, leaves nothing "
     "and works later",
     a_csv_import_the_server_undoes_is_tried_again)


def a_confluence_import_the_server_undoes_is_tried_again(page):
    export = page.appf.file("tc371-confluence.zip", zipped(CONFLUENCE_EXPORT))
    command = (export, "--from", "confluence")
    for answer, children in imports_beside_other_work(page, command, 4):
        same([child["name"] for child in children], ["Release notes"])
        same([made["view_id"] for made in answer["pages"]], [children[0]["view_id"]])


case(371, "appf imports a Confluence export while pages are made beside it, trying again when the server "
     "undoes the import because the workspace changed, and makes its pages once, or gives up, leaves nothing "
     "and works later",
     a_confluence_import_the_server_undoes_is_tried_again)


def cell_of(cells, name, field_id):
    return cells.get(f"{name}-{field_id}", cells.get(name))


def a_cell_given_by_field_id_goes_to_that_field_when_two_fields_share_a_name(page):
    grid = page.sibling("Twins", "grid")
    page.appf.run("db", "field", "add", grid, "Name")
    fields = json.loads(page.appf.run("--json", "db", "fields", grid))
    twins = [field for field in fields if field["name"] == "Name"]
    same(len(twins), 2)
    first = next(field["id"] for field in twins if field["is_primary"])
    second = next(field["id"] for field in twins if not field["is_primary"])
    for given in ((f"{first}=Title", f"{second}=Body"), (f"{second}=Body", f"{first}=Title")):
        cells = [part for cell in given for part in ("--cell", cell)]
        row = json.loads(page.appf.run("--json", "db", "row", "add", grid, *cells))["id"]
        answer = json.loads(page.appf.run("--json", "db", "row", "get", grid, row))
        same((cell_of(answer["cells"], "Name", first), cell_of(answer["cells"], "Name", second)),
             ("Title", "Body"))


case(372, "appf writes a cell given by field id to that field when a new row is added and another "
     "field has the same name", a_cell_given_by_field_id_goes_to_that_field_when_two_fields_share_a_name)


# Two-way relations between two databases: BUG-052.


def fields_by_name(shop):
    return {field["name"]: field for field in json.loads(shop.appf.run("--json", "db", "fields", shop.id))}


def linked(shop, row, field):
    cells = json.loads(shop.appf.run("--json", "db", "row", "get", shop.id, row))["cells"]
    return sorted((cells.get(field) or {}).get("row_ids") or [])


def database_of(shop):
    return json.loads(shop.appf.run("--json", "page", "info", shop.id))["extra"]["database_id"]


def a_relation_between_two_databases_is_two_way(page):
    products, orders = Shop(page, "Products"), Shop(page, "Orders")
    made = json.loads(orders.appf.run("--json", "db", "field", "add", orders.id, "Items", "--type", "relation",
                                      "--relation", products.id, "--two-way", "--reciprocal-name", "Ordered in"))
    items, ordered_in = fields_by_name(orders)["Items"], fields_by_name(products)["Ordered in"]
    same((made["id"], made["reciprocal"]["field_id"]), (items["id"], ordered_in["id"]))
    same({key: items["type_option"].get(key) for key in ("database_id", "is_two_way", "reciprocal_field_id",
                                                          "reciprocal_field_name")},
         {"database_id": database_of(products), "is_two_way": True, "reciprocal_field_id": ordered_in["id"],
          "reciprocal_field_name": "Ordered in"})
    same({key: ordered_in["type_option"].get(key) for key in ("database_id", "is_two_way", "reciprocal_field_id")},
         {"database_id": database_of(orders), "is_two_way": True, "reciprocal_field_id": items["id"]})
    orders.run("row", "set", orders.id, orders.ids["Plum"], "--cell", "Items=Apple,Pear")
    same(linked(products, products.ids["Apple"], "Ordered in"), [orders.ids["Plum"]])
    same(linked(products, products.ids["Pear"], "Ordered in"), [orders.ids["Plum"]])
    products.run("row", "set", products.id, products.ids["Plum"], "--cell", "Ordered in=Apple")
    same(linked(orders, orders.ids["Apple"], "Items"), [products.ids["Plum"]])
    before = sorted(fields_by_name(products))
    again = json.loads(orders.appf.run("--json", "db", "field", "set", orders.id, "Items", "--two-way"))
    same((again["changed"], sorted(fields_by_name(products))), (False, before))
    orders.appf.refuses("db", "field", "set", orders.id, "Items", "--one-way", because="--yes")
    need("Ordered in" in fields_by_name(products), "the field on the other side is gone without --yes")
    gone = json.loads(orders.appf.run("--json", "db", "field", "set", orders.id, "Items", "--one-way", "--yes"))
    same(gone["deleted"]["field_id"], ordered_in["id"])
    need("Ordered in" not in fields_by_name(products), "the field on the other side is still there")
    option = fields_by_name(orders)["Items"]["type_option"]
    same((option.get("is_two_way"), option.get("reciprocal_field_id"), option.get("reciprocal_field_name")),
         (False, None, None))
    same(linked(orders, orders.ids["Plum"], "Items"), sorted([products.ids["Apple"], products.ids["Pear"]]))

    made = json.loads(orders.appf.run("--json", "db", "field", "set", orders.id, "Items", "--two-way"))
    same((made["reciprocal"]["name"], made["reciprocal"]["rows_linked"]), ("Items", 3))
    same(linked(products, products.ids["Apple"], "Items"), [orders.ids["Plum"]])
    same(linked(products, products.ids["Pear"], "Items"), [orders.ids["Plum"]])
    same(linked(products, products.ids["Plum"], "Items"), [orders.ids["Apple"]])
    orders.run("row", "set", orders.id, orders.ids["Pear"], "--cell", "Items=Apple")
    same(linked(products, products.ids["Apple"], "Items"), sorted([orders.ids["Plum"], orders.ids["Pear"]]))
    renamed = json.loads(orders.appf.run("--json", "db", "field", "set", orders.id, "Items", "--two-way",
                                         "--reciprocal-name", "In orders"))
    same((renamed["changed"], renamed["reciprocal"]["field_id"]), (True, made["reciprocal"]["field_id"]))
    same(fields_by_name(orders)["Items"]["type_option"]["reciprocal_field_name"], "In orders")
    same(linked(products, products.ids["Pear"], "In orders"), [orders.ids["Plum"]])

    orders.appf.refuses("db", "field", "add", orders.id, "Parent", "--type", "relation", "--relation", orders.id,
                        "--two-way", because="--reciprocal-name")
    orders.run("field", "add", orders.id, "Parent", "--type", "relation", "--relation", orders.id,
               "--two-way", "--reciprocal-name", "Children")
    orders.run("row", "set", orders.id, orders.ids["Pear"], "--cell", "Parent=Apple")
    same(linked(orders, orders.ids["Apple"], "Children"), [orders.ids["Pear"]])


case(373, "appf makes a relation two-way, as the Two-way relation switch of the web app does: a field in the "
     "other database that links back, links copied to it, links set on either side shown on the other, a "
     "relation to its own database, and back to one-way with --yes", a_relation_between_two_databases_is_two_way)


# Reminders on date cells: fix of BUG-053.


def your_reminders(page):
    """The test user's reminders, by id, as the server stores them for the desktop app."""
    workspace = workspace_id(page)
    me = as_the_web_app(page, "/api/user/profile")["uuid"]
    awareness = uuid.uuid5(uuid.UUID(me), f"user_awareness:{workspace}")
    answer = as_the_web_app(page, f"/api/workspace/v1/{workspace}/collab/{awareness}/json?collab_type=5")
    return {item["id"]: item for item in answer["collab"]["user_awareness"]["reminders"]}


def seconds_of(text):
    return int(datetime.datetime.fromisoformat(text).timestamp())


def nine_the_day_before(event):
    day = datetime.datetime.fromtimestamp(event).replace(hour=0, minute=0, second=0, microsecond=0)
    return int(day.timestamp()) - 15 * 3600


def a_date_cell_gets_a_reminder_that_moves_with_its_date_and_goes_with_none(page):
    grid = page.sibling("Reminders", "grid")
    page.appf.run("db", "field", "add", grid, "Due", "--type", "date")
    page.appf.refuses("db", "row", "add", grid, "--cell", "Name=Early", "--cell", "Due=2027-03-10",
                      "--reminder", "Due=fiveMinsBefore", because="needs a time")
    page.appf.refuses("db", "row", "add", grid, "--cell", "Name=Odd", "--reminder", "Name=oneDayBefore",
                      because="not a date field")
    added = json.loads(page.appf.run("--json", "db", "row", "add", grid, "--cell", "Name=Call",
                                     "--cell", "Due=2027-03-10T10:00:00Z", "--reminder", "Due=oneHourBefore"))
    row = added["id"]
    same([(entry["field"], entry["change"]) for entry in added["reminders"]], [("Due", "added")])

    def due():
        return json.loads(page.appf.run("--json", "db", "row", "get", grid, row))["cells"]["Due"]

    first = due()
    reminder = first["reminder"]
    same((reminder["id"], reminder["option"], reminder["in_your_reminders"]),
         (first["reminder_id"], "oneHourBefore", True))
    same(seconds_of(reminder["scheduled_at"]), seconds_of("2027-03-10T09:00:00+00:00"))
    record = your_reminders(page).get(reminder["id"])
    need(record is not None, "the reminder is not in the user's reminders")
    same({key: record.get(key) for key in ("object_id", "scheduled_at", "is_ack", "is_read", "ty", "title")},
         {"object_id": first_tab(page.appf, grid), "scheduled_at": seconds_of("2027-03-10T09:00:00+00:00"),
          "is_ack": False,
          "is_read": False, "ty": 1, "title": "Reminder"})
    same((record["meta"]["row_id"], record["meta"]["include_time"]), (row, "true"))

    page.appf.run("db", "row", "set", grid, row, "--cell", "Due=2027-03-12T10:00:00Z")
    moved = due()["reminder"]
    same((moved["id"], moved["option"]), (reminder["id"], "oneHourBefore"))
    same(seconds_of(moved["scheduled_at"]), seconds_of("2027-03-12T09:00:00+00:00"))
    same(your_reminders(page)[reminder["id"]]["scheduled_at"], seconds_of("2027-03-12T09:00:00+00:00"))

    page.appf.run("db", "row", "set", grid, row, "--reminder", "Due=oneDayBefore")
    day_before = due()["reminder"]
    same((day_before["id"], day_before["option"]), (reminder["id"], "oneDayBefore"))
    same(seconds_of(day_before["scheduled_at"]), nine_the_day_before(seconds_of("2027-03-12T10:00:00+00:00")))
    shown = page.appf.run("db", "row", "get", grid, row)
    need("reminder oneDayBefore" in shown, shown)

    page.appf.run("db", "row", "set", grid, row, "--reminder", "Due=none")
    gone = due()
    need(not gone.get("reminder_id") and "reminder" not in gone, gone)
    same(seconds_of(gone["start"]), seconds_of("2027-03-12T10:00:00+00:00"))
    need(reminder["id"] not in your_reminders(page), "the reminder is still in the user's reminders")


case(374, "appf sets a reminder on a date cell as the desktop app does: the cell links it, the user's "
     "reminders hold it, a new date moves it, and none removes both",
     a_date_cell_gets_a_reminder_that_moves_with_its_date_and_goes_with_none)


def the_rows_table_shows_each_field_of_a_shared_name_with_its_own_value(page):
    grid = page.sibling("Twins table", "grid")
    page.appf.run("db", "field", "add", grid, "Name")
    fields = json.loads(page.appf.run("--json", "db", "fields", grid))
    twins = [field for field in fields if field["name"] == "Name"]
    first = next(field["id"] for field in twins if field["is_primary"])
    second = next(field["id"] for field in twins if not field["is_primary"])
    row = json.loads(page.appf.run("--json", "db", "row", "add", grid, "--cell", f"{first}=Poster",
                                   "--cell", f"{second}=Labs two and five"))["id"]
    as_view = json.loads(page.appf.run("--json", "db", "rows", grid, "--as-view"))
    cells = next(found["cells"] for found in as_view if found["id"] == row)
    same((cell_of(cells, "Name", first), cell_of(cells, "Name", second)), ("Poster", "Labs two and five"))
    for shown in (page.appf.run("db", "rows", grid), page.appf.run("db", "rows", grid, "--as-view")):
        line = next((line for line in shown.splitlines() if line.startswith(row)), "")
        need(line.count("Poster") == 1 and line.count("Labs two and five") == 1, shown)

    page.appf.run("db", "field", "add", grid, "Score", "--type", "number")
    page.appf.run("db", "field", "add", grid, "Name", "--type", "formula", "--formula", 'prop("Score") * 2')
    fields = json.loads(page.appf.run("--json", "db", "fields", grid))
    formula = next(field["id"] for field in fields if field["name"] == "Name" and field["id"] not in (first, second))
    page.appf.run("db", "row", "set", grid, row, "--cell", "Score=21")
    for args in (("--json", "db", "rows", grid), ("--json", "db", "rows", grid, "--as-view"),
                 ("--json", "db", "row", "get", grid, row)):
        answer = json.loads(page.appf.run(*args))
        cells = answer["cells"] if isinstance(answer, dict) else next(found["cells"] for found in answer
                                                                       if found["id"] == row)
        same((cells.get("Name"), cells.get(f"Name-{second}"), cells.get(f"Name-{formula}")),
             ("Poster", "Labs two and five", "42"))
    line = next(line for line in page.appf.run("db", "rows", grid).splitlines() if line.startswith(row))
    need(line.count("Poster") == 1 and "Labs two and five" in line and "42" in line, line)


case(375, "appf db rows and db row get show each of several fields with the same name, a formula among "
     "them, with its own value under a key that is the same for every row",
     the_rows_table_shows_each_field_of_a_shared_name_with_its_own_value)


def options_of(shop, field):
    found = json.loads(shop.appf.run("--json", "db", "field", "option", "list", shop.id, field))
    return [(option["name"], option["color"]) for option in found["options"]]


def a_shop_with_three_kinds(page):
    shop = Shop(page)
    board = a_shop_board_by_kind(shop)
    shop.run("field", "option", "add", shop.id, "Kind", "Seed")
    shop.run("row", "set", shop.id, shop.ids["Plum"], "--cell", "Kind=Seed")
    return shop, board


def kinds_and_columns(shop, board):
    return [name for name, _ in options_of(shop, "Kind")], [name for name, _ in grouping(shop, board)[1]]


def options_are_listed_in_order_with_their_colours(page):
    shop = Shop(page)
    shop.add_field("Kind", "select")
    same(options_of(shop, "Kind"), [])
    shop.run("field", "option", "add", shop.id, "Kind", "Fruit", "Nut", "Seed")
    found = json.loads(shop.appf.run("--json", "db", "field", "option", "list", shop.id, "kind"))
    same([option["name"] for option in found["options"]], ["Fruit", "Nut", "Seed"])
    need(all(option["id"] and option["color"] for option in found["options"]), found)
    table = shop.run("field", "option", "list", shop.id, "Kind")
    need(all(word in table for word in ("OPTION", "ID", "COLOR", "Fruit", found["options"][0]["id"])), table)
    shop.appf.refuses("db", "field", "option", "list", shop.id, "Price", because="not a select")


def an_option_moves_and_the_board_column_moves_with_it(page):
    shop, board = a_shop_with_three_kinds(page)
    same(kinds_and_columns(shop, board), (["Fruit", "Nut", "Seed"], ["No Kind", "Fruit", "Nut", "Seed"]))
    shop.run("field", "option", "move", shop.id, "Kind", "seed", "--first")
    same(kinds_and_columns(shop, board), (["Seed", "Fruit", "Nut"], ["No Kind", "Seed", "Fruit", "Nut"]))
    shop.run("field", "option", "move", shop.id, "Kind", "Seed", "--after", "Nut")
    same(kinds_and_columns(shop, board), (["Fruit", "Nut", "Seed"], ["No Kind", "Fruit", "Nut", "Seed"]))
    shop.run("field", "option", "move", shop.id, "Kind", "Fruit", "--before", "Seed")
    same(kinds_and_columns(shop, board), (["Nut", "Fruit", "Seed"], ["No Kind", "Nut", "Fruit", "Seed"]))
    shop.run("field", "option", "move", shop.id, "Kind", "Nut", "--last")
    same(kinds_and_columns(shop, board), (["Fruit", "Seed", "Nut"], ["No Kind", "Fruit", "Seed", "Nut"]))
    same(shop.values("Kind"), {"Apple": "Fruit", "Pear": "Nut", "Plum": "Seed"})
    shop.appf.refuses("db", "field", "option", "move", shop.id, "Kind", "Nut", "--before", "Nut",
                      because="next to itself")
    shop.appf.refuses("db", "field", "option", "move", shop.id, "Kind", "Nut", "--before", "Stone",
                      because="no option")


def an_option_is_renamed_and_the_cells_keep_it(page):
    shop, board = a_shop_with_three_kinds(page)
    before = json.loads(shop.appf.run("--json", "db", "field", "option", "list", shop.id, "Kind"))["options"]
    shop.run("field", "option", "rename", shop.id, "Kind", "nut", "Berry")
    after = json.loads(shop.appf.run("--json", "db", "field", "option", "list", shop.id, "Kind"))["options"]
    same([(o["id"], o["color"]) for o in after], [(o["id"], o["color"]) for o in before])
    same([o["name"] for o in after], ["Fruit", "Berry", "Seed"])
    same(shop.values("Kind"), {"Apple": "Fruit", "Pear": "Berry", "Plum": "Seed"})
    same(grouping(shop, board)[1][2], ("Berry", True))
    shop.appf.refuses("db", "field", "option", "rename", shop.id, "Kind", "Berry", "seed",
                      because="already has an option named")


def an_option_gets_each_colour_of_the_option_menu(page):
    shop, _ = a_shop_with_three_kinds(page)
    for colour in ("light-pink", "cream", "charcoal", "sapphire"):
        shop.run("field", "option", "color", shop.id, "Kind", "Fruit", colour)
        same(options_of(shop, "Kind")[0], ("Fruit", colour))
    same(options_of(shop, "Kind")[1][0], "Nut")
    shop.appf.refuses("db", "field", "option", "color", shop.id, "Kind", "Fruit", "teal",
                      because="purple, pink, light-pink")


def options_are_deleted_after_a_yes_and_the_cells_lose_them(page):
    shop, board = a_shop_with_three_kinds(page)
    second = second_tab(shop)
    shop.run("filter", "add", second, "Kind is Fruit, Nut")
    asked = shop.appf.start(["db", "field", "option", "rm", shop.id, "Kind", "Nut", "Seed"])
    need(asked.returncode != 0 and "--yes" in asked.stderr, asked.stderr)
    need("Would delete 2 option(s)" in asked.stdout, asked.stdout)
    counted = json.loads(shop.appf.start(["--json", "db", "field", "option", "rm", shop.id, "Kind", "Nut"]).stdout)
    same([(o["name"], o["cells"]) for o in counted["would_delete"]], [("Nut", 1)])
    same([name for name, _ in options_of(shop, "Kind")], ["Fruit", "Nut", "Seed"])
    shop.run("field", "option", "rm", shop.id, "Kind", "Nut", "Seed", "--yes")
    same([name for name, _ in options_of(shop, "Kind")], ["Fruit"])
    same(grouping(shop, board)[1], [("No Kind", True), ("Fruit", True)])
    same(sorted(shop.names()), ["Apple", "Pear", "Plum"])
    same(shop.values("Kind"), {"Apple": "Fruit", "Pear": "", "Plum": ""})
    need("Kind is Fruit" in shop.run("filter", "list", second), shop.run("filter", "list", second))
    shop.appf.refuses("db", "field", "option", "rm", shop.id, "Kind", "Nut", "--yes", because="no option")


case(376, "appf lists the options of a select field in their order, with their ids and colours",
     options_are_listed_in_order_with_their_colours)
case(377, "appf moves an option of a select field first, last, before or after another, and a board "
     "grouped by the field shows its columns in the new order",
     an_option_moves_and_the_board_column_moves_with_it)
case(378, "appf renames an option in place: it keeps its id and colour, so the cells keep it",
     an_option_is_renamed_and_the_cells_keep_it)
case(379, "appf gives an option each colour of the web app's option menu and refuses an unknown one",
     an_option_gets_each_colour_of_the_option_menu)
case(380, "appf deletes options only after --yes, says how many cells hold each, and the cells, the "
     "board and the filters lose them", options_are_deleted_after_a_yes_and_the_cells_lose_them)


def cell_kinds(page):
    """The kind and text of each block inside the table cells of the page, cell by cell."""
    blocks = page.blocks()
    cells = []
    for at, block in enumerate(blocks):
        if block.kind == "simple_table_cell":
            inside = []
            for child in blocks[at + 1:]:
                if child.depth <= block.depth:
                    break
                inside.append((child.kind, child.text))
            cells.append(inside)
    return cells


def todos_in_a_table_cell(page):
    page.append("| Day | Tasks |\n| --- | --- |\n| Mon | - [ ]<br>- [x] call<br>- [ ] write |\n")
    cells = cell_kinds(page)
    need(cells[3] == [("todo_list", ""), ("todo_list", "call"), ("todo_list", "write")], cells)
    need([block.data.get("checked") for block in page.blocks() if block.kind == "todo_list"]
         == [False, True, False], page.blocks())
    need("| Mon | - [ ]<br>- [x] call<br>- [ ] write |" in page.markdown(), page.markdown())


def lists_in_a_table_cell(page):
    table = "| A |\n| --- |\n| note<br>- one<br>2. two<br>\\- dash<br>`a<br>- b` |\n"
    page.add("table", "--file", page.appf.file("table.md", table))
    cells = cell_kinds(page)
    need(cells[1] == [("paragraph", "note"), ("bulleted_list", "one"), ("numbered_list", "two"),
                      ("paragraph", "- dash\na<br>- b")], cells)


def trailing_no_break_spaces(page):
    page.append("#### h-nbsp: \n\n- li-space: \n- li-nbsp: \n1. new reports: \n")
    texts = [(block.kind, block.text) for block in page.blocks()]
    need(texts == [("heading", "h-nbsp: "), ("bulleted_list", "li-space: "),
                   ("bulleted_list", "li-nbsp: "), ("numbered_list", "new reports: ")], texts)


def a_no_break_space_paragraph(page):
    page.appf.run("doc", "append", page.id, stdin="before\n\n \n\nafter\n")
    texts = [(block.kind, block.text) for block in page.blocks()]
    need(texts == [("paragraph", "before"), ("paragraph", " "), ("paragraph", "after")], texts)


def lines_of_one_paragraph(page):
    page.appf.run("doc", "append", page.id,
                  stdin="first line\nsecond line\n\n> quote one\n> quote two\n\ntext\n- item\n")
    texts = [(block.kind, block.text) for block in page.blocks()]
    need(texts == [("paragraph", "first line\nsecond line"), ("quote", "quote one\nquote two"),
                   ("paragraph", "text"), ("bulleted_list", "item")], texts)


def markdown_of_doc_get_comes_back(page):
    page.appf.run("doc", "append", page.id, stdin=(
        "one\ntwo\n\n \n\n## Plan \n\n"
        "| Day | Tasks |\n| --- | --- |\n| Mon | - [ ] call<br>- write<br>x<br>\\- y |\n"))
    copy = page.sibling("copy")
    page.appf.run("doc", "append", copy, stdin=page.markdown())
    original, copied = page.markdown(), page.appf.run("doc", "get", copy)
    need(copied == original, f"{original!r} came back as {copied!r}")
    kinds = [(block.kind, block.text) for block in page.blocks()]
    need(("paragraph", " ") in kinds and ("todo_list", "call") in kinds
         and ("paragraph", "x\n- y") in kinds, kinds)


case(381, "appf reads to-dos between line breaks in a table cell as to-dos and prints them back",
     todos_in_a_table_cell)
case(382, "appf reads bullets and numbered items in a table cell, and keeps an escaped dash and a "
     "line break in code as text", lists_in_a_table_cell)
case(383, "appf keeps the spaces and no-break spaces at the end of a heading and a list item",
     trailing_no_break_spaces)
case(384, "appf keeps a paragraph that holds only a no-break space", a_no_break_space_paragraph)
case(385, "appf reads lines without a blank line between them as one paragraph, and consecutive "
     "quote lines as one quote", lines_of_one_paragraph)
case(386, "appf reads the Markdown of doc get back into the same blocks: line breaks, a no-break "
     "space paragraph and lists in a table cell", markdown_of_doc_get_comes_back)


def a_new_row(page, name, *arguments):
    grid = page.sibling(name, "grid")
    row = json.loads(page.appf.run("--json", "db", "row", "add", grid, "--cell", "Name=x", *arguments))["id"]
    return grid, row


def a_row_without_a_body_reads_as_an_empty_page(page):
    grid, row = a_new_row(page, "TC-387 rows")
    same(json.loads(page.appf.run("--json", "db", "row", "get", grid, row))["has_doc"], False)
    same(page.appf.run("doc", "get", f"row:{row}"), "")
    same(json.loads(page.appf.run("--json", "doc", "blocks", f"row:{row}"))["blocks"], [])
    same(json.loads(page.appf.run("--json", "doc", "blocks", f"row:{row}", "--all"))["blocks"], [])
    page.appf.refuses("doc", "get", f"row:{row}", "--format", "json", because=f"Row {row} has no body yet")
    page.appf.refuses("doc", "get", "row:a0000009-0000-4000-8000-000000000009",
                      because="No row a0000009-0000-4000-8000-000000000009")
    page.appf.run("doc", "append", f"row:{row}", "Now it has one")
    same(page.appf.run("doc", "get", f"row:{row}"), "Now it has one")


NOTES = "## Notes\n\nPick an icon such as <EMOJI> for the callout.\n"


def top_level_texts(page, row):
    listed = json.loads(page.appf.run("--json", "doc", "blocks", f"row:{row}", "--all"))["blocks"]
    return [(block["depth"], block["type"], block["preview"]) for block in listed]


def a_row_body_is_read_as_doc_append_reads_markdown(page):
    notes = page.appf.file("tc-388/notes.md", NOTES)
    _, row = a_new_row(page, "TC-388 rows", "--doc-file", notes)
    same(top_level_texts(page, row), [(0, "heading", "Notes"),
                                      (0, "paragraph", "Pick an icon such as <EMOJI> for the callout.")])
    need("Pick an icon such as <EMOJI> for the callout." in page.appf.run("doc", "get", f"row:{row}"),
         page.appf.run("doc", "get", f"row:{row}"))


def a_row_upsert_with_a_body_replaces_the_whole_body(page):
    grid = page.sibling("TC-389 rows", "grid")
    upsert = ("--json", "db", "row", "upsert", grid, "--key", "k1", "--cell", "Name=x")
    row = json.loads(page.appf.run(*upsert, "--doc", "First <A> text\n\nSecond paragraph"))["id"]
    same(top_level_texts(page, row), [(0, "paragraph", "First <A> text"), (0, "paragraph", "Second paragraph")])
    again = json.loads(page.appf.run(*upsert, "--doc", "Only <B> now"))
    same(again["id"], row)
    same(top_level_texts(page, row), [(0, "paragraph", "Only <B> now")])
    page.appf.run(*upsert, "--cell", "Name=y")
    same(top_level_texts(page, row), [(0, "paragraph", "Only <B> now")])


case(387, "appf reads the body of a row that has none as an empty page, and names a row that does not "
     "exist", a_row_without_a_body_reads_as_an_empty_page)
case(388, "appf writes the body of a new row with the Markdown reader of doc append, so <WORD> stays "
     "text", a_row_body_is_read_as_doc_append_reads_markdown)
case(389, "appf replaces the whole body of a row with upsert --doc and keeps it without --doc",
     a_row_upsert_with_a_body_replaces_the_whole_body)


def a_callout_icon_that_is_not_one_emoji_is_refused(page):
    for icon in ("not an emoji at all", "text-flow-rows"):
        page.appf.refuses("doc", "add", page.id, "callout", "Remember", "--icon", icon,
                          because="is not an emoji")
    need(all(block.kind != "callout" for block in page.blocks()), page.blocks())
    page.add("callout", "Remember", "--icon", "💡")
    holds(page.block("callout"), "Remember", {"icon": "💡", "icon_type": "emoji"})


def a_bookmark_without_a_scheme_gets_https(page):
    page.add("bookmark", "--url", "www.example.com")
    holds(page.block("link_preview"), None, {"url": "https://www.example.com", "preview_type": "bookmark"})
    page.appf.refuses("doc", "add", page.id, "embed", "--url", "not a link", because="is not a web address")
    need(len([block for block in page.blocks() if block.kind == "link_preview"]) == 1, page.blocks())


def an_empty_first_line_stays_with_keep_empty_start(page):
    page.add("text", "")
    page.add("heading1", "Project Overview", "--keep-empty-start")
    page.appf.run("doc", "image", page.id, "--url", f"{SITE}/a.png", "--keep-empty-start")
    page.appf.run("doc", "video", page.id, "--url", f"{SITE}/v.mp4", "--keep-empty-start")
    same([(block.kind, block.text) for block in page.blocks()],
         [("paragraph", ""), ("heading", "Project Overview"), ("image", ""), ("video", "")])


def an_image_width_with_decimals_is_kept(page):
    page.appf.run("doc", "image", page.id, "--url", f"{SITE}/a.png", "--width", "347.6484375")
    page.add("image", "--url", f"{SITE}/b.png", "--width", "320")
    widths = [block.data.get("width") for block in page.blocks() if block.kind == "image"]
    same(widths, [347.6484375, 320])
    page.appf.refuses("doc", "image", page.id, "--url", f"{SITE}/c.png", "--width", "0", because="--width")


def an_image_is_aligned_left(page):
    page.appf.run("doc", "image", page.id, "--url", f"{SITE}/a.png")
    image = page.block("image")
    page.appf.run("doc", "align", page.id, "--", image.id, "left")
    same(page.block("image").data.get("align"), "left")


def a_video_and_a_pdf_are_aligned(page):
    page.appf.run("doc", "video", page.id, "--url", f"{SITE}/v.mp4")
    page.add("pdf", "--url", f"{SITE}/paper.pdf")
    for kind, side in (("video", "right"), ("pdf", "left")):
        page.appf.run("doc", "align", page.id, "--", page.block(kind).id, side)
        same(page.block(kind).data.get("align"), side)
    page.add("code", "x = 1")
    page.appf.refuses("doc", "align", page.id, "--", page.block("code").id, "left", because="code block")


case(390, "appf refuses a callout --icon that is not one emoji and takes one emoji",
     a_callout_icon_that_is_not_one_emoji_is_refused)
case(391, "appf puts https:// before a bookmark address written without a scheme and refuses text "
     "that is no web address", a_bookmark_without_a_scheme_gets_https)
case(392, "appf doc add, doc image and doc video keep the empty first paragraph with --keep-empty-start",
     an_empty_first_line_stays_with_keep_empty_start)
case(393, "appf keeps an image width with decimals, as the web app does",
     an_image_width_with_decimals_is_kept)
case(394, "appf doc align puts an image left, as the Align button of the image toolbar",
     an_image_is_aligned_left)
case(395, "appf doc align aligns a video and a PDF and still refuses a code block",
     a_video_and_a_pdf_are_aligned)


def a_mention_of_an_unknown_page_id_is_refused(page):
    unknown = "0f0f0f0f-1111-4222-8333-444444444444"
    page.appf.refuses("doc", "add", page.id, "text", f"x @[p]({unknown})", because=unknown)
    page.appf.refuses("doc", "append", page.id, f"y @[p]({unknown})", because="no page")
    need(all(block.text == "" for block in page.blocks()), page.blocks())
    target = page.sibling("Target")
    page.add("text", f"z @[Target]({target})")
    need(f"]({target})" in page.markdown(), page.markdown())


case(396, "appf refuses a mention of a page id that is not in the workspace and writes nothing",
     a_mention_of_an_unknown_page_id_is_refused)


# Database fixes of BUG-061, BUG-062 and BUG-085.


def cells_by_name(page, grid):
    rows = json.loads(page.appf.run("--json", "db", "rows", grid))
    return {row["cells"]["Name"]: row["cells"] for row in rows if row["cells"].get("Name")}


def a_usd_number_cell_reads_as_the_web_app_writes_it(page):
    grid = page.sibling("TC-397 costs", "grid")
    page.appf.run("db", "field", "add", grid, "Budget", "--type", "number", "--number-format", "usd")
    page.appf.run("db", "field", "add", grid, "Half", "--type", "formula", "--formula", 'prop("Budget") / 2',
                  "--number-format", "usd")
    page.appf.run("db", "field", "add", grid, "Plain", "--type", "number")
    for name, budget in ("Big", "10000"), ("None", "0"), ("Odd", "1234.5"):
        page.appf.run("db", "row", "add", grid, "--cell", f"Name={name}", "--cell", f"Budget={budget}",
                      "--cell", "Plain=42.50")
    cells = cells_by_name(page, grid)
    same({name: (cells[name]["Budget"], cells[name]["Half"]) for name in ("Big", "None", "Odd")},
         {"Big": ("$10,000", "$5,000"), "None": ("$0", "$0"), "Odd": ("$1,234.5", "$617.25")})
    same(cells["Big"]["Plain"], "42.50")
    big = next(row["id"] for row in json.loads(page.appf.run("--json", "db", "rows", grid))
               if row["cells"].get("Name") == "Big")
    row = json.loads(page.appf.run("--json", "db", "row", "get", grid, big))
    same(row["cells"]["Budget"], "$10,000")
    need("$10,000.00" not in page.appf.run("db", "rows", grid), page.appf.run("db", "rows", grid))


def a_date_field_keeps_its_format_where_the_web_app_reads_it(page):
    calls = page.sibling("TC-398 calls", "grid")
    page.appf.run("db", "field", "add", calls, "Reported", "--type", "date", "--date-format", "friendly",
                  "--time-format", "24")
    database = json.loads(page.appf.run("--json", "page", "info", calls))["extra"]["database_id"]
    fields = {field["name"]: field for field in json.loads(page.appf.run("--json", "db", "fields", calls))}
    stored = as_the_web_app(page, f"/api/workspace/v1/{workspace_id(page)}/collab/{database}/json?collab_type=1")
    option = stored["collab"]["database"]["fields"][fields["Reported"]["id"]]["type_option"]["2"]
    same((option.get("date_format_v2"), option.get("time_format_v2")), (3, 1))
    same((option.get("date_format"), option.get("time_format")), (3, 1))
    page.appf.run("db", "row", "add", calls, "--cell", "Name=Call", "--cell", "Reported=2026-08-23T14:00:00Z")
    log = page.sibling("TC-398 log", "grid")
    page.appf.run("db", "field", "add", log, "Calls", "--type", "relation", "--relation", calls)
    page.appf.run("db", "field", "add", log, "First", "--type", "rollup", "--through", "Calls",
                  "--target", "Reported", "--calculate", "earliest")
    page.appf.run("db", "row", "add", log, "--cell", "Name=Week", "--cell", "Calls=Call")
    here = datetime.datetime.fromtimestamp(seconds_of("2026-08-23T14:00:00+00:00"))
    same(cells_by_name(page, log)["Week"]["First"], here.strftime("%b %d, %Y %H:%M"))


def count_rollups_of_a_row_with_no_linked_rows_read_zero(page):
    tasks = page.sibling("TC-399 tasks", "grid")
    page.appf.run("db", "field", "add", tasks, "Done2", "--type", "checkbox")
    page.appf.run("db", "field", "add", tasks, "State", "--type", "select")
    page.appf.run("db", "field", "option", "add", tasks, "State", "Done", "Open")
    projects = page.sibling("TC-399 projects", "grid")
    page.appf.run("db", "field", "add", projects, "Tasks", "--type", "relation", "--relation", tasks)
    for name, settings in (("Completed", ("--target", "Done2", "--calculate", "count-checked")),
                           ("Total", ("--target", "Name", "--calculate", "count")),
                           ("Finished", ("--target", "State", "--calculate", "count-value", "--option", "Done")),
                           ("Share", ("--target", "Done2", "--calculate", "percent-checked"))):
        page.appf.run("db", "field", "add", projects, name, "--type", "rollup", "--through", "Tasks", *settings)
    page.appf.run("db", "row", "add", projects, "--cell", "Name=Empty project")
    cells = cells_by_name(page, projects)["Empty project"]
    same([cells.get(name) for name in ("Completed", "Total", "Finished", "Share")], ["0", "0", "0", ""])


case(397, "appf db rows shows a USD number cell as the web app does, without trailing zeros",
     a_usd_number_cell_reads_as_the_web_app_writes_it)


case(398, "appf stores a field's date and time format where the web app reads them, and reads them "
     "back", a_date_field_keeps_its_format_where_the_web_app_reads_it)


case(399, "appf shows count rollups of a row with no linked rows as 0, as the web app does",
     count_rollups_of_a_row_with_no_linked_rows_read_zero)


def field_commands_take_a_field_id_that_starts_with_a_dash(page):
    grid = page.sibling("Ids", "grid")
    dashed = None
    for number in range(300):
        page.appf.run("db", "field", "add", grid, f"S{number}", "--type", "select")
        dashed = next((field for field in json.loads(page.appf.run("--json", "db", "fields", grid))
                       if field["id"].startswith("-")), None)
        if dashed:
            break
    need(dashed, "no field id started with - in 300 new fields")
    page.appf.run("db", "field", "option", "add", grid, dashed["id"], "Open")
    need("Open" in page.appf.run("db", "field", "option", "list", grid, dashed["id"]), dashed)
    page.appf.run("db", "field", "width", grid, dashed["id"], "200")
    page.appf.run("db", "field", "move", grid, "Name", "--after", dashed["id"])
    page.appf.run("db", "field", "rm", grid, dashed["id"], "--yes")
    ids = [field["id"] for field in json.loads(page.appf.run("--json", "db", "fields", grid))]
    need(dashed["id"] not in ids, ids)


def db_fields_lists_the_fields_in_the_grids_order(page):
    shop = Shop(page)
    for field, kind in ("Kickoff", "date"), ("Budget", "number"), ("Lead", "text"):
        shop.add_field(field, kind)
    shop.run("field", "move", shop.id, "Budget", "--after", "Name")
    _, in_the_grid = view_columns(shop)
    for _ in range(3):
        same(field_names(shop), in_the_grid)
    same(in_the_grid[:2], ["Name", "Budget"])


case(400, "appf db field commands take a field id that starts with a dash",
     field_commands_take_a_field_id_that_starts_with_a_dash)


case(401, "appf db fields lists the fields in the grid's order every time",
     db_fields_lists_the_fields_in_the_grids_order)


def checklist_tasks(shop, row):
    cell = stored_cells(shop, row)["Tasks"]
    ticked = cell["selected_option_ids"]
    return [(task["name"], task["id"] in ticked) for task in cell["options"]]


def two_checklist_tasks_of_the_same_name_are_kept(page):
    shop = Shop(page)
    shop.add_field("Tasks", "checklist")
    row = shop.ids["Apple"]
    shop.run("row", "set", shop.id, row, "--cell",
             'Tasks=[{"name":"CSV","done":false},{"name":"CSV","done":true}]')
    same(checklist_tasks(shop, row), [("CSV", False), ("CSV", True)])
    shop.run("row", "set", shop.id, row, "--cell", 'Tasks={"add":["CSV"]}')
    same(checklist_tasks(shop, row), [("CSV", False), ("CSV", True), ("CSV", False)])
    shop.appf.refuses("db", "row", "set", shop.id, row, "--cell", 'Tasks={"check":["CSV"]}',
                      because="3 checklist tasks are named \"CSV\"")
    same(checklist_tasks(shop, row), [("CSV", False), ("CSV", True), ("CSV", False)])
    added = json.loads(shop.appf.run("--json", "db", "row", "add", shop.id, "--cell", "Name=Kiwi", "--cell",
                                     'Tasks=["CSV",{"name":"CSV","done":true}]'))["id"]
    same(checklist_tasks(shop, added), [("CSV", False), ("CSV", True)])


case(402, "appf keeps two checklist tasks of the same name, as the web app does, and refuses to tick "
     "one of them by name", two_checklist_tasks_of_the_same_name_are_kept)


def a_new_board_is_the_page_the_sidebar_shows(page):
    lines = page.appf.run("page", "create", page.id, "TC-403 board", "--layout", "board").splitlines()
    board = lines[0]
    need(len(lines) == 3 and lines[1].startswith("view ") and lines[2].startswith("database "), lines)
    inner = lines[1].split()[1]
    listed = {child["view_id"]: child for child in json.loads(page.appf.run("--json", "ls", page.id))}
    need(board in listed and inner not in listed, f"the page under the parent is not {board}: {listed}")
    same(listed[board]["name"], "TC-403 board")
    info = json.loads(page.appf.run("--json", "page", "info", board))
    same((info.get("name"), info.get("layout")), ("TC-403 board", 2))
    same((info.get("extra") or {}).get("embedded"), True)
    same([child["view_id"] for child in info.get("children") or []], [inner])
    same(json.loads(page.appf.run("--json", "page", "info", inner)).get("name"), "Board")
    page.appf.run("page", "icon", board, "🚀")
    same((json.loads(page.appf.run("--json", "page", "info", board)).get("icon") or {}).get("value"), "🚀")
    same(json.loads(page.appf.run("--json", "page", "info", inner)).get("icon"), None)
    same(len(json.loads(page.appf.run("--json", "db", "rows", board))), 3)


def new_pages_go_first_whatever_their_kind_or_after_the_named_page(page):
    made = {name: page.appf.create(page.id, name, layout)
            for name, layout in (("One", "document"), ("Two", "document"), ("Grid three", "grid"),
                                 ("Four", "document"))}

    def names():
        return [child["name"] for child in json.loads(page.appf.run("--json", "ls", page.id))]

    same(names(), ["Four", "Grid three", "Two", "One"])
    page.appf.run("page", "create", page.id, "Five", "--layout", "board", "--after", made["Two"])
    page.appf.run("page", "create", page.id, "Six", "--after", made["One"])
    same(names(), ["Four", "Grid three", "Two", "Five", "One", "Six"])
    page.appf.refuses("page", "create", page.id, "Seven", "--after", page.parent, because="not a page right under")
    same(len(names()), 6)


case(403, "appf page create --layout board prints the page the sidebar shows, so page icon acts on it",
     a_new_board_is_the_page_the_sidebar_shows)


case(404, "appf page create puts documents and databases first, as the web app does, or after --after",
     new_pages_go_first_whatever_their_kind_or_after_the_named_page)


def empty_paragraphs_come_back_through_doc_get_and_append(page):
    page.add("text", "one", "--keep-empty-start")
    page.add("text", "")
    page.add("text", "two")
    shape = [("paragraph", ""), ("paragraph", "one"), ("paragraph", ""), ("paragraph", "two")]
    same([(block.kind, block.text) for block in page.blocks()], shape)
    markdown = page.markdown()
    same(markdown, "&nbsp;\n\none\n\n&nbsp;\n\ntwo")
    copy = page.sibling("copy")
    page.appf.run("doc", "append", copy, stdin=markdown + "\n")
    same(page.appf.run("doc", "get", copy), markdown)
    same(page.appf.run("doc", "get", page.sibling("empty")), "")


def a_callout_and_a_page_icon_take_exactly_one_emoji(page):
    for text in ("💡💡", "日本", "café", "a💡"):
        for command in (("doc", "add", page.id, "callout", "Note", "--icon", text),
                        ("page", "icon", page.id, text)):
            result = page.appf.start(command)
            need(result.returncode == 1 and "is not an emoji" in result.stderr,
                 f"appf {' '.join(command)}: exit {result.returncode} {result.stderr.strip()}")
    need(all(block.kind != "callout" for block in page.blocks()), page.blocks())
    same(icon(page)[1], "")
    emoji = ["👨‍👩‍👧", "🇧🇷", "1️⃣", "👍🏽"]
    for one in emoji:
        page.add("callout", "Note", "--icon", one)
    same([block.data.get("icon") for block in page.blocks() if block.kind == "callout"], emoji)
    page.appf.run("page", "icon", page.id, "🏳️‍🌈")
    same(icon(page), (0, "🏳️‍🌈"))


case(405, "appf doc get prints an empty paragraph as &nbsp;, and doc append reads it back as one "
     "empty paragraph", empty_paragraphs_come_back_through_doc_get_and_append)


case(406, "appf takes exactly one emoji as a callout --icon and a page icon and refuses two emoji "
     "or letters", a_callout_and_a_page_icon_take_exactly_one_emoji)


def after_takes_the_name_of_a_page_under_the_parent(page):
    made = {name: page.appf.create(page.id, name, "document") for name in ("One", "Two")}

    def names():
        return [child["name"] for child in json.loads(page.appf.run("--json", "ls", page.id))]

    same(names(), ["Two", "One"])
    page.appf.run("page", "create", page.id, "Three", "--layout", "board", "--after", "One")
    same(names(), ["Two", "One", "Three"])
    page.appf.run("page", "create", page.id, "Four", "--after", made["Two"])
    same(names(), ["Two", "Four", "One", "Three"])
    page.appf.run("page", "move", made["Two"], page.id, "--after", "Three")
    same(names(), ["Four", "One", "Three", "Two"])
    page.appf.refuses("page", "create", page.id, "Five", "--after", "Nope",
                      because="Children: Four, One, Three, Two")
    page.appf.refuses("page", "move", made["One"], page.id, "--after", "Nope",
                      because="Children: Four, One, Three, Two")
    same(names(), ["Four", "One", "Three", "Two"])


case(407, "appf page create --after and page move --after take the name of a page right under the "
     "parent, as well as its view id", after_takes_the_name_of_a_page_under_the_parent)


def rows_show_their_columns_in_the_order_of_the_grid(page):
    grid = page.sibling("TC-408 grid", "grid")
    page.appf.run("db", "field", "add", grid, "Price", "--type", "number")
    page.appf.run("db", "field", "add", grid, "Due", "--type", "date")
    page.appf.run("db", "field", "move", grid, "Due", "--after", "Name")
    order = ["Name", "Due", "Type", "Done", "Price"]
    same(page.appf.run("db", "rows", grid).splitlines()[0].split()[1:], order)
    same(page.appf.run("db", "rows", grid, "--as-view").splitlines()[0].split()[1:], order)
    listed = ", ".join(f'"{name}"' for name in order)
    page.appf.refuses("db", "rows", grid, "--sort", "Nope", because=f"(fields: {listed})")
    page.appf.refuses("db", "rows", grid, "--filter", "Nope is 1", because=f"(fields: {listed})")


def a_date_cell_shows_in_the_format_of_its_field_and_the_local_time(page):
    grid = page.sibling("TC-409 grid", "grid")
    page.appf.run("db", "field", "add", grid, "Due", "--type", "date", "--date-format", "friendly",
                  "--time-format", "24")
    page.appf.run("db", "row", "add", grid, "--cell", "Name=A", "--cell", "Due=2026-12-18T15:30:00Z")
    here = datetime.datetime.fromtimestamp(seconds_of("2026-12-18T15:30:00+00:00"))
    wanted = here.strftime("%b %d, %Y %H:%M")
    for extra in ((), ("--as-view",)):
        shown = page.appf.run("db", "rows", grid, *extra)
        need(wanted in shown and "UTC" not in shown, shown)
    rows = json.loads(page.appf.run("--json", "db", "rows", grid))
    row = next(row for row in rows if row["cells"].get("Name") == "A")
    due = row["cells"]["Due"]
    need(seconds_of(due["start"]) == seconds_of("2026-12-18T15:30:00+00:00") and "shown" not in due, due)
    shown = page.appf.run("db", "row", "get", grid, row["id"])
    need(wanted in shown and "UTC" not in shown, shown)


case(408, "appf db rows shows the columns in the order of the grid, with and without --as-view, and an "
     "unknown field lists the fields in that order", rows_show_their_columns_in_the_order_of_the_grid)


case(409, "appf db rows and db row get show a date cell in the date and time format of its field and "
     "the local time zone, and --json keeps the stored value",
     a_date_cell_shows_in_the_format_of_its_field_and_the_local_time)


def new_row(appf, grid, *arguments):
    return json.loads(appf.run("--json", "db", "row", "add", grid, *arguments))["id"]


def rows_of(appf, grid):
    return json.loads(appf.run("--json", "db", "rows", grid))


def a_row_given_by_its_title_is_refused_in_the_words_of_appf(page):
    grid = page.sibling("TC-410 grid", "grid")
    first = new_row(page.appf, grid, "--cell", "Name=First")
    before = rows_of(page.appf, grid)
    for arguments in (("get", grid, "First"),
                      ("set", grid, "First", "--cell", "Name=x"),
                      ("rm", grid, "First", "--yes"),
                      ("rm", grid, first, "First", "--yes"),
                      ("duplicate", grid, "First"),
                      ("add", grid, "--cell", "Name=Second", "--before", "First"),
                      ("add", grid, "--cell", "Name=Second", "--after", "First")):
        result = page.appf.start(("db", "row", *arguments))
        need(result.returncode != 0, f"accepted: db row {' '.join(arguments)}")
        told = result.stderr
        need("'First' is not a row id" in told and "appf db rows" in told, told)
        need("uuid" not in told and "HTTP" not in told, told)
    same(rows_of(page.appf, grid), before)


case(410, "appf db row get, set, rm, duplicate and add --before/--after refuse the title of a row in "
     "their own words, say where the ids are and write nothing",
     a_row_given_by_its_title_is_refused_in_the_words_of_appf)


def a_read_shows_the_colour_and_the_marks_of_text(page):
    page.add("text", "Welcome to the [Insert Your Company Name] **community**.")
    page.add("text", "Welcome to the [Insert Your Company Name] **community**.")
    first, second = page.blocks()
    page.appf.run("doc", "text-color", page.id, "--match", "[Insert Your Company Name]", "--", first.id, "#9e9e9e")
    page.appf.run("doc", "text-background", page.id, "--match", "Welcome", "--", first.id, "mango")

    def texts(*extra):
        listed = json.loads(page.appf.run("--json", "doc", "blocks", page.id, *extra))["blocks"]
        return [block.get("text") for block in listed]

    same(texts()[0], [
        {"insert": "Welcome", "attributes": {"bg_color": "#fae9c3", "af_background_color": "bg-color-4"},
         "text_background": "mango"},
        {"insert": " to the "},
        {"insert": "[Insert Your Company Name]", "attributes": {"font_color": "0xff9e9e9e"},
         "text_color": "#9e9e9e"},
        {"insert": " "},
        {"insert": "community", "attributes": {"bold": True}},
        {"insert": "."},
    ])
    same(texts("--all"), texts())
    for run in texts()[0]:
        for key, command in (("text_color", "text-color"), ("text_background", "text-background")):
            if key in run:
                page.appf.run("doc", command, page.id, "--match", run["insert"], "--", second.id, run[key])
    copy = texts()
    same(copy[1], copy[0])


def an_image_on_the_page_takes_a_width(page):
    page.append(f"Before\n\n![]({SITE}/a.png)\n\nAfter")
    image = page.block("image")
    need("width" not in image.data, image)
    page.appf.run("doc", "align", page.id, "--", image.id, "left")
    page.appf.run("doc", "image-width", page.id, "--", image.id, "347.6484375")
    resized = page.block("image")
    same((resized.id, resized.data.get("width"), resized.data.get("align"), resized.data.get("url")),
         (image.id, 347.6484375, "left", f"{SITE}/a.png"))
    page.appf.run("doc", "image-width", page.id, "--", image.id, "300")
    same(page.block("image").data.get("width"), 300)
    page.appf.run("doc", "image-width", page.id, "--", image.id, "default")
    need("width" not in page.block("image").data, page.block("image"))
    page.appf.refuses("doc", "image-width", page.id, "--", image.id, "0", because="width in pixels")
    page.appf.refuses("doc", "image-width", page.id, "--", page.block("paragraph").id, "300",
                      because="Nothing was changed")
    same([block.kind for block in page.blocks()], ["paragraph", "image", "paragraph"])


def the_help_names_underline_and_strikethrough(page):
    for command in (("save",), ("doc", "append"), ("doc", "add"), ("doc", "set-text")):
        shown = page.appf.run(*command, "--help")
        for mark in ("<u>underline</u>", "~~strikethrough~~"):
            need(mark in shown, f"appf {' '.join(command)} --help does not name {mark}")
    page.append("Get <u>in line</u> now, ~~not later~~")
    same(page.only_block().text, "Get in line now, not later")
    need("Get <u>in line</u> now, ~~not later~~" in page.markdown(), page.markdown())


def a_callout_takes_a_text_colour_of_its_own(page):
    page.add("callout", "Remember: a line")
    page.add("text", "plain")
    callout = page.block("callout")
    page.appf.run("doc", "block-background", page.id, "--", callout.id, "olive")
    page.appf.run("doc", "callout-text-color", page.id, "--", callout.id, "jade")
    holds(page.block("callout"), "Remember: a line",
          {"bgColor": "appflowy_them_color_tint6", "textColor": "appflowy_them_color_tint8"})
    listed = json.loads(page.appf.run("--json", "doc", "blocks", page.id))["blocks"]
    same(listed[0]["text"], [{"insert": "Remember: a line"}])
    page.appf.run("doc", "callout-text-color", page.id, "--", callout.id, "default")
    holds(page.block("callout"), None,
          {"bgColor": "appflowy_them_color_tint6", "textColor": "appflowy_them_color_tint10"})
    taken = ("Give one of default, mauve, lavender, lilac, mallow, camellia, rose, papaya, mango, lemon, "
             "olive, grass, jade, azure\n")
    for colour in ("purple", "iron", "#123456"):
        page.appf.refuses("doc", "callout-text-color", page.id, "--", callout.id, colour,
                          because=f"'{colour}' is not a text colour of a callout. {taken}")
    holds(page.block("callout"), None,
          {"bgColor": "appflowy_them_color_tint6", "textColor": "appflowy_them_color_tint10"})
    page.appf.refuses("doc", "callout-text-color", page.id, "--", page.block("paragraph").id, "jade",
                      because="Nothing was changed")


case(411, "appf --json doc blocks shows the marks of each piece of text, and its text colour and "
     "background as doc text-color and doc text-background take them, so a copy can be checked",
     a_read_shows_the_colour_and_the_marks_of_text)


case(412, "appf doc image-width sets and takes away the width of an image that is on the page, and "
     "the block keeps its id", an_image_on_the_page_takes_a_width)


case(413, "the help of save, doc append, doc add and doc set-text names <u>underline</u> and "
     "~~strikethrough~~", the_help_names_underline_and_strikethrough)


def saved(page, name, markdown):
    made = json.loads(page.appf.run("--json", "save", page.parent, name, "--file",
                                    page.appf.file(f"{name}.md", markdown)))
    return made["page"]["view_id"]


def save_writes_a_table_in_the_order_of_the_markdown(page):
    table = "| A | B | C |\n| --- | --- | --- |\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |"
    same(page.appf.run("doc", "get", saved(page, "TC-414 table", table + "\n")), table)
    among = f"Intro\n\n{table}\n\n- a\n  - a1\n    - a1x\n  - a2\n\n> quote\n\nend"
    same(page.appf.run("doc", "get", saved(page, "TC-414 among", among + "\n")), among)
    page.append(table)
    same(page.markdown(), table)


case(414, "appf save writes a Markdown table with its rows and cells in the order of the Markdown, as "
     "doc append does", save_writes_a_table_in_the_order_of_the_markdown)


def a_name_two_fields_share_always_means_the_first_field_of_the_view(page):
    grid = page.sibling("TC-415 grid", "grid")
    appf = page.appf
    appf.run("db", "field", "add", grid, "Name", "--type", "text")
    fields = json.loads(appf.run("--json", "db", "fields", grid))
    first, second = [field["id"] for field in fields if field["name"] == "Name"]
    need(fields[0]["id"] == first and fields[0]["is_primary"], fields)
    other = f"Name-{second}"
    wanted = {}
    for number in range(6):
        wanted[new_row(appf, grid, "--cell", f"Name=Added{number}")] = (f"Added{number}", "")
    wanted[new_row(appf, grid, "--cell", "Name=Title", "--cell", f"{second}=Body")] = ("Title", "Body")
    wanted[new_row(appf, grid, "--cell", f"{second}=Body", "--cell", "Name=Title")] = ("Title", "Body")
    wanted[new_row(appf, grid, "--cell", f"{first}=ById", "--cell", f"{second}=Other")] = ("ById", "Other")
    for number, row in enumerate(list(wanted)[:4]):
        appf.run("db", "row", "set", grid, row, "--cell", f"Name=Set{number}")
        wanted[row] = (f"Set{number}", wanted[row][1])
    for number in range(4):
        made = json.loads(appf.run("--json", "db", "row", "upsert", grid, "--key", f"key{number}",
                                   "--cell", f"Name=Upserted{number}"))
        wanted[made["id"]] = (f"Upserted{number}", "")
    found = {row["id"]: (row["cells"].get("Name") or "", row["cells"].get(other) or "")
             for row in rows_of(appf, grid) if row["id"] in wanted}
    same(found, wanted)


case(415, "appf db row add, set and upsert put a cell given by a name that two fields share into the "
     "first of them in the order of the view, in every run, and a field id names its field",
     a_name_two_fields_share_always_means_the_first_field_of_the_view)


def field_line(appf, database, name):
    lines = appf.run("db", "fields", database).splitlines()
    return next(line for line in lines if line.split()[1:2] == [name])


def fields_show_the_date_and_time_format_of_a_date_field(page):
    grid = page.sibling("TC-416 grid", "grid")
    page.appf.run("db", "field", "add", grid, "Due", "--type", "date", "--date-format", "friendly",
                  "--time-format", "24")
    page.appf.run("db", "field", "add", grid, "Made", "--type", "created-time", "--date-format", "iso")
    need(field_line(page.appf, grid, "Due").endswith("friendly, 24-hour"), field_line(page.appf, grid, "Due"))
    need(field_line(page.appf, grid, "Made").endswith("iso"), field_line(page.appf, grid, "Made"))
    page.appf.run("db", "field", "set", grid, "Due", "--date-format", "iso", "--time-format", "12")
    need(field_line(page.appf, grid, "Due").endswith("iso, 12-hour"), field_line(page.appf, grid, "Due"))


case(416, "appf db fields shows the date and time format of a date and a created-time field, also after "
     "db field set changes it", fields_show_the_date_and_time_format_of_a_date_field)


def a_row_template_is_made_copied_set_as_default_and_deleted(page):
    shop = Shop(page, "TC-417 shop")

    def template(*arguments):
        return json.loads(shop.appf.run("--json", "db", "template", *arguments))

    def listed():
        return [(found["name"], found["default"]) for found in template("list", shop.id)["templates"]]

    made = template("add", shop.id, "Bug report", "--cell", "Price=7", "--cell", "Due=2026-12-20",
                    "--cell", "Paid=true")
    found = template("list", shop.id)["templates"]
    same([(one["id"], one["name"], one["default"], one["has_body"], one["fields"]) for one in found],
         [(made["id"], "Bug report", False, False, ["Name", "Price", "Due", "Paid"])])
    shop.run("row", "add", shop.id, "--template", "Bug report")
    shop.run("row", "add", shop.id, "--template", made["id"], "--cell", "Name=Crash", "--cell", "Price=9")
    rows = {row["cells"]["Name"]: row["cells"] for row in shop.rows()}
    apple = rows["Apple"]
    same((rows["Bug report"]["Paid"], rows["Crash"]["Paid"]), (apple["Paid"], apple["Paid"]))
    same(float(rows["Bug report"]["Price"]), 7.0)
    same(float(rows["Crash"]["Price"]), 9.0)
    need(rows["Bug report"]["Due"]["start"].startswith("2026-12-20"), rows["Bug report"]["Due"])

    template("add", shop.id, "Chore", "--default")
    same(listed(), [("Bug report", False), ("Chore", True)])
    copy = template("duplicate", shop.id, "Bug report")
    same((copy["name"], copy["source_id"]), ("Bug report (Copy)", made["id"]))
    same(listed(), [("Bug report", False), ("Bug report (Copy)", False), ("Chore", True)])
    shop.run("row", "add", shop.id, "--template", copy["id"])
    same(float({row["cells"]["Name"]: row["cells"] for row in shop.rows()}["Bug report (Copy)"]["Price"]), 7.0)

    renamed = template("rename", shop.id, "Bug report (Copy)", "Defect")
    same((renamed["id"], renamed["old_name"], renamed["name"], renamed["changed"]),
         (copy["id"], "Bug report (Copy)", "Defect", True))
    same(listed(), [("Bug report", False), ("Defect", False), ("Chore", True)])
    same(template("rename", shop.id, copy["id"], "Defect")["changed"], False)
    shop.run("row", "add", shop.id, "--template", "Defect")
    same(float({row["cells"]["Name"]: row["cells"] for row in shop.rows()}["Defect"]["Price"]), 7.0)
    shop.appf.refuses("db", "template", "rename", shop.id, "Bug report (Copy)", "Other",
                      because="No row template")
    shop.appf.refuses("db", "template", "rename", shop.id, "Defect", " ", because="needs a name")
    template("rename", shop.id, "defect", "Bug report (Copy)")

    same(template("default", shop.id, copy["id"])["default"], copy["id"])
    same(listed(), [("Bug report", False), ("Bug report (Copy)", True), ("Chore", False)])
    same(template("default", shop.id, "--clear")["default"], None)
    same(listed(), [("Bug report", False), ("Bug report (Copy)", False), ("Chore", False)])
    shop.run("template", "default", shop.id, "chore")

    shop.appf.refuses("db", "template", "rm", shop.id, "Chore", because="Run it again with --yes")
    same(len(listed()), 3)
    same(template("rm", shop.id, "Chore", "--yes")["was_default"], True)
    same(listed(), [("Bug report", False), ("Bug report (Copy)", False)])
    shop.run("template", "rm", shop.id, made["id"], "--yes")
    same(listed(), [("Bug report (Copy)", False)])

    before = len(shop.rows())
    shop.appf.refuses("db", "template", "add", shop.id, "Named twice", "--cell", "Name=Other",
                      because="the primary cell of a template is its name")
    shop.appf.refuses("db", "template", "add", shop.id, "With a time", "--cell", "Due=2026-12-20T10:00:00Z",
                      because="one day")
    shop.appf.refuses("db", "template", "duplicate", shop.id, "Chore", because="No row template")
    shop.appf.refuses("db", "template", "default", shop.id, "Chore", because="No row template")
    shop.appf.refuses("db", "row", "add", shop.id, "--template", "Chore", because="No row template")
    same((listed(), len(shop.rows())), ([("Bug report (Copy)", False)], before))


case(417, "appf makes a row template with its cells, copies it, renames it, sets and clears the default one "
     "and deletes one, as the menu next to New does, and a row starts from a template appf made",
     a_row_template_is_made_copied_set_as_default_and_deleted)


def an_unknown_field_of_a_cell_lists_the_fields_in_the_order_of_the_grid(page):
    grid = page.sibling("TC-418 grid", "grid")
    appf = page.appf
    for name in ("Alpha", "Beta", "Gamma", "Delta", "Epsilon"):
        appf.run("db", "field", "add", grid, name)
    appf.run("db", "field", "move", grid, "Epsilon", "--after", "Name")
    row = new_row(appf, grid, "--cell", "Name=A")
    order = ["Name", "Epsilon", "Type", "Done", "Alpha", "Beta", "Gamma", "Delta"]
    listed = '(fields: ' + ", ".join(f'"{name}"' for name in order) + ')'
    for _ in range(2):
        appf.refuses("db", "row", "add", grid, "--cell", "Nope=1", because=listed)
        appf.refuses("db", "row", "set", grid, row, "--cell", "Nope=1", because=listed)
        appf.refuses("db", "row", "upsert", grid, "--key", "k1", "--cell", "Nope=1", because=listed)
        appf.refuses("db", "field", "option", "add", grid, "Nope", "x", because=listed)
        appf.refuses("db", "field", "option", "list", grid, "Nope", because=listed)
        for command, *rest in (("rename", "Y"), ("rm", "--yes"), ("type", "number"), ("hide",), ("show",),
                               ("move", "--before", "Name"), ("width", "200"), ("wrap", "on"),
                               ("clear", "--yes"), ("duplicate",)):
            appf.refuses("db", "field", command, grid, "Nope", *rest, because=listed)


case(418, "appf db row add, set, upsert and every db field command that names a field list the fields in "
     "the order of the grid when a field name is not known",
     an_unknown_field_of_a_cell_lists_the_fields_in_the_order_of_the_grid)


def fields_name_the_options_a_rollup_counts(page):
    orders = page.sibling("TC-419 orders", "grid")
    items = page.sibling("TC-419 items", "grid")
    page.appf.run("db", "field", "option", "add", items, "Type", "Red", "Green", "Blue")
    page.appf.run("db", "field", "add", orders, "Items", "--type", "relation", "--relation", items)
    rollup = ("--type", "rollup", "--through", "Items", "--target", "Type", "--calculate")
    page.appf.run("db", "field", "add", orders, "One", *rollup, "count-value", "--option", "Red")
    page.appf.run("db", "field", "add", orders, "Two", *rollup, "percent-value", "--option", "Red",
                  "--option", "Green")
    page.appf.run("db", "field", "add", orders, "All", *rollup, "count")

    def shows(field, text):
        need(field_line(page.appf, orders, field).endswith(text), field_line(page.appf, orders, field))

    shows("One", "count-value of Type (Red) through Items")
    shows("Two", "percent-value of Type (Red, Green) through Items")
    shows("All", "count of Type through Items")
    page.appf.run("db", "field", "set", orders, "One", "--option", "Blue")
    shows("One", "count-value of Type (Blue) through Items")


case(419, "appf db fields names the options that a count-value or percent-value rollup counts, also after "
     "db field set changes them", fields_name_the_options_a_rollup_counts)


def row_get_shows_the_body_of_a_row_as_doc_get_does(page):
    grid = page.sibling("TC-420 grid", "grid")
    appf = page.appf
    body = "First line.\n\nSecond line.\n\n- [ ] task"
    row = new_row(appf, grid, "--cell", "Name=a", "--doc", body)
    same(appf.run("doc", "get", f"row:{row}"), body)
    shown = appf.run("db", "row", "get", grid, row)
    need(shown.endswith(f"document:\n{body}"), shown)
    same(json.loads(appf.run("--json", "db", "row", "get", grid, row))["doc"], body)
    plain = new_row(appf, grid, "--cell", "Name=b")
    need("document:" not in appf.run("db", "row", "get", grid, plain), "a row with no body shows one")
    need(not json.loads(appf.run("--json", "db", "row", "get", grid, plain)).get("doc"), "a body")


case(420, "appf db row get shows the body of a row block by block, as doc get row:ROW prints it, in the "
     "text and in doc of --json", row_get_shows_the_body_of_a_row_as_doc_get_does)


def an_uploaded_file_id_ends_with_a_bare_dot(page):
    page.appf.run("file", "upload", page.appf.file("tc421.txt", "Note"), "--to", page.id)
    page.add("pdf", "--file", page.appf.file("tc421.pdf", PAPER))
    stored = [line.split()[0] for line in page.appf.run("file", "ls", page.id).splitlines() if "=." in line]
    need(len(stored) == 2 and all(name.endswith("=.") for name in stored), stored)


case(421, "The id of a file that appf uploads ends with a bare dot, as the documents of appf say",
     an_uploaded_file_id_ends_with_a_bare_dot)
case(422, "appf doc callout-text-color sets the text colour of a callout, as the callout menu of the "
     "web app does, and a colour it does not take is refused with the colours it takes",
     a_callout_takes_a_text_colour_of_its_own)


def a_local_file_goes_into_a_media_cell_with_its_name_and_kind(page):
    grid = page.sibling("TC-423 grid", "grid")
    page.appf.run("db", "field", "add", grid, "Photos", "--type", "media")
    photo = page.appf.file("TC-423/photo.png", PHOTO)
    paper = page.appf.file("TC-423/paper.pdf", PAPER)

    def files(row):
        return json.loads(page.appf.run("--json", "db", "row", "get", grid, row))["cells"]["Photos"]["files"]

    def shown(row):
        return [(file["name"], file["file_type"], file["upload_type"]) for file in files(row)]

    one = json.loads(page.appf.run("--json", "db", "row", "add", grid, "--cell", "Name=one", "--cell",
                                   f"Photos={paper},{photo}"))["id"]
    same(shown(one), [("paper.pdf", 3, 2), ("photo.png", 1, 2)])
    of_the_grid = [file["file_id"] for file in json.loads(page.appf.run("--json", "file", "ls", grid))]
    same(sorted(of_the_grid), sorted(file["url"].rsplit("/", 1)[1] for file in files(one)))
    page.appf.run("db", "row", "cover", grid, one, "--media", "Photos")
    address = files(one)[1]["url"]
    same(json.loads(page.appf.run("--json", "db", "row", "get", grid, one))["cover"]["data"], address)
    copy = page.appf.file("TC-423/back.png", b"")
    page.appf.run("file", "download", address, "--output", copy, "--force")
    with open(copy, "rb") as file:
        same(file.read(), PHOTO)
    two = json.loads(page.appf.run("--json", "db", "row", "add", grid, "--cell", "Name=two"))["id"]
    stored = json.loads(page.appf.run("--json", "file", "upload", photo, "--to", grid))["url"]
    page.appf.run("db", "row", "set", grid, two, "--cell", f"Photos={stored}")
    same([(file["file_type"], file["upload_type"], file["url"]) for file in files(two)], [(1, 2, stored)])
    page.appf.run("db", "row", "cover", grid, two, "--media", "Photos")
    page.appf.refuses("db", "row", "set", grid, two, "--cell", "Photos=TC-423/none.png",
                      because="no such local file")
    same(len(files(two)), 1)

    def stored_files():
        return sorted(file["file_id"] for file in json.loads(page.appf.run("--json", "file", "ls", grid)))

    page.appf.run("db", "field", "add", grid, "Due", "--type", "date")
    page.appf.run("db", "row", "upsert", grid, "--key", "TC-423 key", "--cell", "Name=three")
    extra = page.appf.file("TC-423/extra.bin", b"a file that is not stored")
    before = stored_files()
    for cell, reason in (("Type=NoSuchOption", "NoSuchOption"), ("Due=no day", "no day")):
        page.appf.refuses("db", "row", "set", grid, two, "--cell", f"Photos={extra}", "--cell", cell,
                          because=reason)
        page.appf.refuses("db", "row", "upsert", grid, "--key", "TC-423 key", "--cell", f"Photos={extra}",
                          "--cell", cell, because=reason)
        page.appf.refuses("db", "row", "add", grid, "--cell", f"Photos={extra}", "--cell", cell,
                          because=reason)
        same(stored_files(), before)
    same(len(files(two)), 1)


case(423, "appf db row add and db row set upload a local file into a media cell with its name and kind, "
     "as the web app does, appf file ls lists it as a file of the grid, an image stored with appf file "
     "upload can be the cover of the row, and no file is uploaded when the row refuses another cell",
     a_local_file_goes_into_a_media_cell_with_its_name_and_kind)


def a_media_field_shows_or_hides_its_file_names(page):
    grid = page.sibling("TC-424 grid", "grid")

    def hidden(field):
        fields = json.loads(page.appf.run("--json", "db", "fields", grid))
        content = next(item for item in fields if item["name"] == field)["type_option"]["content"]
        return (json.loads(content) if isinstance(content, str) else content)["hide_file_names"]

    def shows(field, text):
        need(field_line(page.appf, grid, field).endswith(text), field_line(page.appf, grid, field))

    page.appf.run("db", "field", "add", grid, "Images", "--type", "media")
    same(hidden("Images"), True)
    shows("Images", "file names hidden")
    page.appf.run("db", "field", "set", grid, "Images", "--file-names", "show")
    same(hidden("Images"), False)
    shows("Images", "file names shown")
    page.appf.run("db", "field", "set", grid, "Images", "--file-names", "hide")
    same(hidden("Images"), True)
    page.appf.run("db", "field", "add", grid, "More", "--type", "media", "--file-names", "show")
    same(hidden("More"), False)
    page.appf.refuses("db", "field", "set", grid, "Name", "--file-names", "show",
                      because="--file-names is for a media field")


case(424, "appf db field set --file-names and db field add --file-names show or hide the file names of a "
     "media field, as the switch in the menu of the field does, and db fields shows which",
     a_media_field_shows_or_hides_its_file_names)


def a_wrap_switch_that_changes_nothing_says_so_in_words_that_fit(page):
    grid = page.sibling("TC-425 grid", "grid")

    def wrap(switch):
        return page.appf.run("db", "field", "wrap", grid, "Type", switch)

    wrap("on")
    same(wrap("off"), 'Field "Type" does not wrap its text in "Grid"')
    same(wrap("off"), 'Field "Type" does not wrap its text in "Grid" (it already did not)')
    same(wrap("on"), 'Field "Type" wraps its text in "Grid"')
    same(wrap("on"), 'Field "Type" wraps its text in "Grid" (it already did)')


case(425, "appf db field wrap says that nothing changed in words that fit the switch: it already did, "
     "or it already did not", a_wrap_switch_that_changes_nothing_says_so_in_words_that_fit)


def a_heading_and_a_numbered_item_keep_the_blanks_at_their_start(page):
    page.add("heading2", " Action steps")
    page.add("numbered-list", " lead number")
    page.add("bulleted-list", " lead bullet")
    page.add("todo", " lead todo")
    page.add("quote", " lead quote")
    page.add("heading1", "\ttab head")
    texts = [" Action steps", " lead number", " lead bullet", " lead todo", " lead quote", "\ttab head"]
    written = [(block.kind, block.text) for block in page.blocks()]
    same([text for _, text in written], texts)
    markdown = page.appf.file("TC-426.md", page.markdown() + "\n")
    copy = json.loads(page.appf.run("--json", "save", page.parent, "TC-426 copy", "--file", markdown))
    answer = json.loads(page.appf.run("--json", "doc", "blocks", copy["page"]["view_id"], "--all"))
    same(len(answer["blocks"]), len(texts))
    same(page.appf.run("doc", "get", copy["page"]["view_id"]), page.markdown())
    page.appf.run("doc", "append", page.id, "--file", markdown)
    same([(block.kind, block.text) for block in page.blocks()], written + written)


case(426, "appf doc append and save keep the spaces and tabs at the start of a heading and of a "
     "numbered list item, so doc get and then save or doc append give the same page",
     a_heading_and_a_numbered_item_keep_the_blanks_at_their_start)


def levels(page, view_id):
    other = type(page).__new__(type(page))
    other.appf, other.parent, other.id = page.appf, page.parent, view_id
    return [(block.kind, block.text, block.depth) for block in other.blocks()]


def doc_append_keeps_the_order_of_a_nested_list(page):
    lists = {
        "bulleted_list": "- a\n  - a1\n    - a1x\n  - a2\n  - a3",
        "numbered_list": "1. b\n  1. b1\n    1. b1x\n  2. b2\n  3. b3",
        "todo_list": "- [ ] c\n  - [ ] c1\n    - [x] c1x\n  - [ ] c2\n  - [ ] c3",
    }
    shapes = [
        "- d\n  - d1\n  - d2\n    - d2x\n  - d3",
        "- e\n  - e1\n    - e1x\n    - e1y\n    - e1z\n  - e2\n    - e2x\n  - e3\n  - e4",
        "- f\n  - f1\n    - f1x\n      - deep1\n        - deeper\n      - deep2\n      - deep3\n    - f1y\n  - f2",
        "- g\n  - g1\n    > quoted\n    under g1\n  - g2\n  under g",
        "- p\n  - p1\n- q\n- r\n  - r1\n- s",
    ]
    written = ["before", *lists.values(), *shapes, "after"]
    for markdown in written:
        page.appf.run("doc", "append", page.id, "--file", page.appf.file("TC-428.md", markdown + "\n"))
    whole = "\n\n".join(written) + "\n"
    at_once = page.sibling("TC-428 at once")
    page.appf.run("doc", "append", at_once, "--file", page.appf.file("TC-428 whole.md", whole))
    as_saved = levels(page, saved(page, "TC-428 saved", whole))
    same(levels(page, page.id), as_saved)
    same(levels(page, at_once), as_saved)
    wanted = [("paragraph", "before", 0)]
    for kind, name in zip(lists, "abc"):
        wanted += [(kind, name, 0), (kind, name + "1", 1), (kind, name + "1x", 2),
                   (kind, name + "2", 1), (kind, name + "3", 1)]
    same(as_saved[:16], wanted)
    same(as_saved[39:45], [("bulleted_list", "g", 0), ("bulleted_list", "g1", 1), ("quote", "quoted", 2),
                           ("paragraph", "under g1", 2), ("bulleted_list", "g2", 1),
                           ("paragraph", "under g", 1)])
    same(page.markdown(), page.appf.run("doc", "get", at_once))


def a_space_at_the_end_of_a_cell_is_lost(page):
    page.add("table", "--file", page.appf.file("tc427.md", "| Question |\n| --- |\n| Why? |\n"))
    cell = next(block for block in page.blocks() if block.text == "Why?")
    page.appf.run("doc", "set-text", page.id, "--", cell.id, "Why? ")
    need("Why? " in texts(page), texts(page))
    copied = page.appf.run("doc", "get", page.id)
    page.append(copied)
    if texts(page).count("Why? ") == 2:
        raise GapClosed("the space at the end of a cell comes back")
    same(texts(page).count("Why?"), 1)


case(427, "A space at the end of a table cell comes back through doc get and save",
     a_space_at_the_end_of_a_cell_is_lost, FAIL, gap="BUG-113")
case(428, "appf doc append stores a nested list, bulleted, numbered or to-do, in the order of the "
     "Markdown, as save does, also when an item comes after one that has items of its own",
     doc_append_keeps_the_order_of_a_nested_list)


def a_deleted_row_is_left_out_of_a_relation_cell_and_of_a_formula_over_it(page):
    appf = page.appf
    tasks = page.sibling("TC-429 tasks", "grid")
    projects = page.sibling("TC-429 projects", "grid")
    made = {name: new_row(appf, tasks, "--cell", f"Name={name}") for name in ("t1", "t2", "t3")}
    appf.run("db", "field", "add", projects, "Tasks", "--type", "relation", "--relation", tasks)
    appf.run("db", "field", "add", projects, "Via", "--type", "formula", "--formula", 'prop("Tasks")')
    appf.run("db", "field", "add", projects, "Count", "--type", "rollup", "--through", "Tasks",
             "--target", "Name", "--calculate", "count")
    project = new_row(appf, projects, "--cell", "Name=p1", "--cell", "Tasks=t1,t2,t3")

    def shown():
        table = appf.run("db", "rows", projects, "--filter", "Name is p1").splitlines()
        need(len(table) == 3, table)
        one = appf.run("db", "row", "get", projects, project).splitlines()
        cell = {line.split()[0]: " ".join(line.split()[1:]) for line in one if line[:1].isupper()}
        return table[1], (cell["Tasks"], cell["Via"], cell["Count"])

    line, cells = shown()
    need(line.count("t1, t2, t3") == 2, line)
    same(cells, ("t1, t2, t3", "t1, t2, t3", "3"))
    appf.run("db", "row", "rm", tasks, made["t2"], "--yes")
    line, cells = shown()
    need(line.count("t1, t3") == 2 and "t2" not in line, line)
    same(cells, ("t1, t3", "t1, t3", "3"))
    appf.run("db", "row", "rm", tasks, made["t1"], made["t3"], "--yes")
    line, cells = shown()
    need("t1" not in line and "t3" not in line, line)
    same(cells, ("", "", "3"))

    def names(condition):
        found = json.loads(appf.run("--json", "db", "rows", projects, "--filter", condition))
        return sorted(row["cells"]["Name"] for row in found if row["cells"].get("Name"))

    new_row(appf, projects, "--cell", "Name=p2")
    same(names("Tasks is not empty"), ["p1"])
    same(names("Tasks is empty"), ["p2"])


case(429, "appf db rows and db row get leave a row that was deleted from its database out of a relation "
     "cell and of a formula over it, as the web app does, and a rollup and a filter on the relation "
     "still count it, as the web app does",
     a_deleted_row_is_left_out_of_a_relation_cell_and_of_a_formula_over_it)


def row_get_lists_the_fields_in_the_order_of_the_grid(page):
    grid = page.sibling("TC-430 grid", "grid")
    appf = page.appf
    appf.run("db", "field", "add", grid, "Due", "--type", "date")
    appf.run("db", "field", "add", grid, "Amount", "--type", "number")
    appf.run("db", "field", "move", grid, "Due", "--after", "Name")
    row = new_row(appf, grid, "--cell", "Name=A")
    shown = appf.run("db", "row", "get", grid, row).splitlines()
    names = [line.split()[0] for line in shown[shown.index(next(l for l in shown if l.startswith("FIELD"))) + 1:]]
    same(names, ["Name", "Due", "Type", "Done", "Amount"])


case(430, "appf db row get lists the fields of a row in the order of the grid, as db rows and db fields do",
     row_get_lists_the_fields_in_the_order_of_the_grid)


def field_add_names_the_type_of_every_new_field(page):
    grid = page.sibling("TC-431 grid", "grid")
    kinds = ("text", "number", "date", "select", "multiselect", "checkbox", "url", "checklist",
             "person", "media", "time", "created-time", "edited-time", "created-by", "edited-by")
    for kind in kinds:
        said = page.appf.run("db", "field", "add", grid, f"F {kind}", "--type", kind)
        need(said.startswith(f'Added field "F {kind}" ({kind}) '), said)
    said = page.appf.run("db", "field", "add", grid, "F plain")
    need(said.startswith('Added field "F plain" (text) '), said)
    said = page.appf.run("db", "field", "add", grid, "F euro", "--type", "number", "--number-format", "eur")
    need(said.startswith('Added field "F euro" (number) '), said)


case(431, "appf db field add names the type of the new field, also for the types the server makes and "
     "for a field added with no --type", field_add_names_the_type_of_every_new_field)


def space_rename_gives_a_space_a_new_name(page):
    appf = page.appf
    space = appf.run("space", "create", "TC-432 old", "--icon", "map_travel/airplane", "--color", "orange")
    try:
        child = appf.run("page", "create", space, "Child")
        appf.run("space", "rename", "TC-432 old", "TC-432 new")
        found = spaces(page)
        need("TC-432 old" not in found, found)
        same(found["TC-432 new"]["view_id"], space)
        same(found["TC-432 new"]["extra"]["space_icon"], "map_travel/airplane")
        same([view["view_id"] for view in json.loads(appf.run("--json", "ls", "TC-432 new"))], [child])
        appf.refuses("space", "rename", child, "Other", because="not a space")
        appf.refuses("space", "rename", space, " ", because="cannot be empty")
        need("TC-432 new" in spaces(page), spaces(page))
    finally:
        appf.run("space", "delete", space, "--yes")


case(432, "appf space rename gives a space a new name and keeps its id, icon and pages, and refuses a page "
     "and an empty name", space_rename_gives_a_space_a_new_name)


def an_option_after_a_list_is_not_a_part_of_the_list(page):
    appf = page.appf
    workspace = workspace_id(page)
    appf.run("doc", "append", page.id, "one\n\ntwo\n\nthree\n\nfour")
    ids = [block.id for block in page.blocks()]
    appf.run("doc", "rm-block", page.id, ids[0], "-w", workspace)
    same([block.id for block in page.blocks()], ids[1:])
    said = json.loads(appf.run("doc", "rm-block", page.id, ids[1], ids[2], "--workspace", workspace, "--json"))
    same(sorted(said["removed"]), sorted(ids[1:3]))
    appf.refuses("doc", "rm-block", page.id, ids[3], ids[3], "-w", because="a value is required for")
    same([block.id for block in page.blocks()], ids[3:])
    grid = page.sibling("TC-433 grid", "grid")
    appf.run("db", "field", "add", grid, "Level", "--type", "select")
    appf.run("db", "field", "option", "add", grid, "Level", "Low", "-x", "-w", workspace)
    listed = json.loads(appf.run("--json", "db", "field", "option", "list", grid, "Level"))
    same([option["name"] for option in listed["options"]], ["Low", "-x"])


case(433, "appf reads -w and --json after the ids of doc rm-block and the names of db field option add as "
     "options, not as ids or names", an_option_after_a_list_is_not_a_part_of_the_list)


def append_to_a_row_names_the_row(page):
    appf = page.appf
    for command in ("get", "blocks", "append", "video", "image", "rm-block", "add"):
        need("row:<ROW_ID>" in appf.run("doc", command, "--help"), command)
    grid = page.sibling("TC-434 grid", "grid")
    row = new_row(appf, grid, "--cell", "Name=A")
    document = json.loads(appf.run("--json", "doc", "append", f"row:{row}", "first"))["view_id"]
    said = appf.run("doc", "append", f"row:{row}", "second")
    same(said.strip(), f"Added 1 block(s) to row:{row} (document {document})")
    same(appf.run("doc", "get", f"row:{row}").split(), ["first", "second"])
    appf.run("doc", "append", page.id, "first")
    same(appf.run("doc", "append", page.id, "second").strip(), f"Added 1 block(s) to {page.id}")


case(434, "appf doc append names the row it wrote to, and the help of the doc commands names row:ROW_ID",
     append_to_a_row_names_the_row)


def the_settings_of_a_table_change_as_its_menus_change_them(page):
    appf = page.appf
    page.add("table", "| Day | Mon |\n| --- | --- |\n| Work | |\n| Home | |")
    table = page.block("simple_table")
    appf.run("doc", "table", page.id, "--header-row", "off", "--header-column", "on", "--row-color", "1=lemon",
             "--row-color", "2=azure", "--column-color", "0=lilac", "--column-width", "0=143.4",
             "--column-width", "1=200", "--", table.id)
    wanted = {"enable_header_row": False, "enable_header_column": True,
              "row_colors": {"1": "bg-color-5", "2": "bg-color-12"}, "column_colors": {"0": "bg-color-16"},
              "column_widths": {"0": 143.4, "1": 200}}
    same(page.block("simple_table").data, wanted)
    said = json.loads(appf.run("--json", "doc", "table", page.id, "--row-color", "1=default", "--column-width",
                               "1=default", "--", table.id))
    wanted["row_colors"] = {"2": "bg-color-12"}
    wanted["column_widths"] = {"0": 143.4}
    same((said["changed"], said["data"]), (True, wanted))
    for setting, because in (("--row-color=3=rose", "there is no row 3"), ("--column-width=2=200", "no column 2"),
                             ("--column-width=0=119", "120 or more"), ("--row-color=1=purple", "Give one of")):
        appf.refuses("doc", "table", page.id, setting, "--", table.id, because=because)
    cell = page.block("simple_table_cell")
    appf.refuses("doc", "table", page.id, "--header-row", "on", "--", cell.id, because=table.id)
    same(page.block("simple_table").data, wanted)


case(435, "appf doc table sets the header row and column, the colours of rows and columns and the widths of "
     "columns of a table that exists", the_settings_of_a_table_change_as_its_menus_change_them)


ROWS_ICON = "interface_essential/text-flow-rows"


def a_callout_takes_an_icon_of_the_icon_tab(page):
    appf = page.appf

    def stored(color):
        return {"groupName": "interface_essential", "iconName": "text-flow-rows", "color": color}

    page.add("callout", "Plain", "--icon", ROWS_ICON)
    page.add("callout", "Blue", "--icon", ROWS_ICON, "--color", "blue")
    plain, blue = page.blocks()
    same([(block.data["icon_type"], json.loads(block.data["icon"])) for block in (plain, blue)],
         [("icon", stored("")), ("icon", stored("0xFF409BF8"))])
    appf.run("doc", "block-background", page.id, plain.id, "olive")
    appf.run("doc", "callout-icon", page.id, plain.id, "--icon", ROWS_ICON, "--color", "green")
    data = page.blocks()[0].data
    same((json.loads(data["icon"]), data["bgColor"]), (stored("0xFF2AC985"), "appflowy_them_color_tint6"))
    appf.run("doc", "callout-icon", page.id, plain.id, "💡")
    holds(page.blocks()[0], "Plain", {"icon": "💡", "icon_type": "emoji", "version": 1})
    appf.run("doc", "callout-icon", page.id, plain.id, "--remove")
    holds(page.blocks()[0], "Plain", {"icon": "", "icon_type": "icon", "version": 1})
    page.add("quote", "No icon")
    appf.refuses("doc", "callout-icon", page.id, page.block("quote").id, "💡", because="is a quote block")
    appf.refuses("doc", "callout-icon", page.id, blue.id, "--icon", "text-flow-rows", because="GROUP/NAME")
    appf.refuses("doc", "callout-icon", page.id, blue.id, "💡", "--color", "red", because="--color goes with")
    same(json.loads(page.blocks()[1].data["icon"]), stored("0xFF409BF8"))


case(436, "appf adds a callout with an icon of the Icon tab and its colour, and doc callout-icon changes or "
     "removes the icon of a callout on the page", a_callout_takes_an_icon_of_the_icon_tab)


def text_pieces(page):
    """The pieces of the text of each block, with their marks, as the page stores them."""
    listed = json.loads(page.appf.run("--json", "doc", "blocks", page.id, "--all"))["blocks"]
    return [[(piece["insert"], piece.get("attributes", {})) for piece in block.get("text", [])]
            for block in listed]


def a_font_goes_on_a_text_or_a_part_of_it(page):
    font = {"font_family": "Playfair Display"}
    page.append("#### WHO **WE** ARE")
    block = page.only_block().id
    page.appf.run("doc", "font", page.id, block, "Playfair Display")
    same(text_pieces(page), [[("WHO ", font), ("WE", {**font, "bold": True}), (" ARE", font)]])
    page.appf.run("doc", "font", page.id, block, "default")
    same(text_pieces(page), [[("WHO ", {}), ("WE", {"bold": True}), (" ARE", {})]])
    page.appf.run("doc", "font", page.id, block, "Playfair Display", "--match", "ARE")
    changed = [[("WHO ", {}), ("WE", {"bold": True}), (" ", {}), ("ARE", font)]]
    same(text_pieces(page), changed)
    page.appf.refuses("doc", "font", page.id, block, "Lora", "--match", "are", because="does not hold")
    page.appf.refuses("doc", "font", page.id, block, "a;b", because="not the name of a font")
    same(text_pieces(page), changed)


case(437, "appf doc font sets the font of the text of a block or of a part of it, and default takes it away",
     a_font_goes_on_a_text_or_a_part_of_it)


def a_select_field(page, grid, name, *options, kind="select"):
    page.appf.run("db", "field", "add", grid, name, "--type", kind)
    page.appf.run("db", "field", "option", "add", grid, name, *options)


def type_options(page, grid):
    fields = json.loads(page.appf.run("--json", "db", "fields", grid))
    return {field["name"]: field["type_option"] for field in fields}


def a_column_of_one_board_moves_and_the_options_stay(page):
    appf = page.appf
    grid = page.sibling("TC-438 grid", "grid")
    a_select_field(page, grid, "Stage", "Prioritized", "Validated", "Researching")
    boards = []
    for name in ("By stage", "Other"):
        boards.append(appf.run("db", "view", "add", grid, "--layout", "board", "--name", name))
        appf.run("db", "view", "group", boards[-1], "--by", "Stage")

    def columns(board):
        groups = json.loads(appf.run("--json", "db", "view", "group", board))["groups"]
        return [group["name"] for group in groups]

    def move(*arguments):
        return appf.run("db", "view", "column", "move", boards[0], *arguments)

    start = ["No Stage", "Prioritized", "Validated", "Researching"]
    same(columns(boards[0]), start)
    said = move("Researching", "--before", "Prioritized")
    need("Researching" in said and "By stage" in said, said)
    same(columns(boards[0]), ["No Stage", "Researching", "Prioritized", "Validated"])
    move("prioritized", "--last")
    same(columns(boards[0]), ["No Stage", "Researching", "Validated", "Prioritized"])
    move("No Stage", "--after", "Validated")
    same(columns(boards[0]), ["Researching", "Validated", "No Stage", "Prioritized"])
    move("No Stage", "--first")
    same(columns(boards[0]), ["No Stage", "Researching", "Validated", "Prioritized"])
    need("(no change)" in move("No Stage", "--first"), "a move to the same place is no change")
    appf.refuses("db", "view", "column", "move", boards[0], "Missing", "--first", because="no group")
    appf.refuses("db", "view", "column", "move", grid, "Researching", "--first", because="not a board")
    same(columns(boards[0]), ["No Stage", "Researching", "Validated", "Prioritized"])
    same(columns(boards[1]), start)
    listed = json.loads(appf.run("--json", "db", "field", "option", "list", grid, "Stage"))
    same([option["name"] for option in listed["options"]], start[1:])


case(438, "appf db view column move puts the columns of one board in another order, and the options of the "
     "field and the other boards keep theirs", a_column_of_one_board_moves_and_the_options_stay)


def a_sub_page_mention_survives_doc_get_and_doc_append(page):
    appf = page.appf
    child = appf.create(page.id, "Welcome email")

    def mentions(of):
        return [marks["mention"] for pieces in text_pieces(of) for _, marks in pieces if "mention" in marks]

    page.append(f"- [ ] Create an automated @[Welcome email](subpage:{child})that triggers @[x]({child})")
    written = mentions(page)
    same(written, [{"type": "childPage", "page_id": child}, {"type": "page", "page_id": child}])
    shown = page.markdown()
    need(f"@[Welcome email](subpage:{child})that" in shown, shown)
    copy = Page(appf, page.parent, "TC-439 copy")
    copy.append(shown)
    same(mentions(copy), written)
    block = page.only_block().id
    appf.run("doc", "set-text", page.id, block, f"Now @[x](subpage:{child})", "--replace-all")
    same(mentions(page), written[:1])
    appf.refuses("doc", "set-text", page.id, block, "No mention", because="sub-page mention")
    appf.refuses("doc", "append", page.id, f"y @[p](subpage:{uuid.uuid4()})", because="no page")
    same(mentions(page), written[:1])


case(439, "appf writes a sub-page mention inside a line, and doc get prints it so that it can be written back",
     a_sub_page_mention_survives_doc_get_and_doc_append)


def a_toggle_folds_and_unfolds(page):
    appf = page.appf
    page.add("toggle-heading3", "More", "--collapsed")
    page.add("toggle-list", "Open")
    heading, plain = page.blocks()
    same((heading.data, plain.data), ({"collapsed": True, "level": 3}, {"collapsed": False}))
    appf.run("doc", "toggle", page.id, "--unfold", "--", heading.id)
    said = json.loads(appf.run("--json", "doc", "toggle", page.id, "--fold", "--", plain.id))
    same((said["collapsed"], said["changed"]), (True, True))
    same([(block.id, block.data, block.text) for block in page.blocks()],
         [(heading.id, {"collapsed": False, "level": 3}, "More"), (plain.id, {"collapsed": True}, "Open")])
    need("already" in appf.run("doc", "toggle", page.id, "--fold", "--", plain.id), "it was folded already")
    page.add("text", "line")
    appf.refuses("doc", "toggle", page.id, "--fold", "--", page.block("paragraph").id, because="Nothing was changed")
    appf.refuses("doc", "add", page.id, "text", "x", "--collapsed", because="--collapsed does not go with")


case(440, "appf doc toggle folds and unfolds a toggle list and a toggle heading, and doc add --collapsed starts "
     "one folded", a_toggle_folds_and_unfolds)


def shares_and_texts(page):
    """The share of the width of each column, with the texts inside it."""
    found = []
    for block in page.blocks():
        if block.kind == "simple_column":
            found.append((round(block.data["ratio"], 6), []))
        elif found and block.depth > 1:
            found[-1][1].append(block.text)
    return found


def a_columns_block_gets_more_columns(page):
    appf = page.appf
    page.add("columns", *(part for day in ("Mon", "Tue", "Wed", "Thu", "Fri") for part in ("--text", day)))
    same(shares_and_texts(page), [(0.2, [day]) for day in ("Mon", "Tue", "Wed", "Thu", "Fri")])
    block = page.block("simple_columns")
    said = json.loads(appf.run("--json", "doc", "columns", page.id, "--add", "### Sat\n\n- [ ] rest", "--add", "Sun",
                               "--at", "5", "--", block.id))
    same(len(said["added"]), 2)
    share = round(1 / 7, 6)
    same(shares_and_texts(page), [(share, [day]) for day in ("Mon", "Tue", "Wed", "Thu", "Fri")]
         + [(share, ["Sat", "rest"]), (share, ["Sun"])])
    appf.run("doc", "columns", page.id, "--add", "First", "--at", "0", "--", block.id)
    same(shares_and_texts(page)[0], (0.125, ["First"]))
    before = shares_and_texts(page)
    appf.refuses("doc", "columns", page.id, "--add", "", "--add", "", "--add", "", "--", block.id, because="at most 10")
    appf.refuses("doc", "columns", page.id, "--add", "x", "--", said["added"][0], because=block.id)
    appf.refuses("doc", "add", page.id, "columns", "--count", "11", because="2 to 10")
    same(shares_and_texts(page), before)


case(441, "appf makes a columns block of more than four columns, and doc columns --add adds a column to one that "
     "exists", a_columns_block_gets_more_columns)


def the_columns_of_a_block_get_their_own_widths(page):
    appf = page.appf
    page.add("columns", "--text", "a", "--text", "b", "--text", "c")
    block = page.block("simple_columns")
    appf.run("doc", "columns", page.id, "--ratios", "0.5,0.3,0.2", "--", block.id)
    same(shares_and_texts(page), [(0.5, ["a"]), (0.3, ["b"]), (0.2, ["c"])])
    appf.run("doc", "columns", page.id, "--add", "d", "--ratios", "0.4,0.3,0.2,0.1", "--", block.id)
    wanted = [(0.4, ["a"]), (0.3, ["b"]), (0.2, ["c"]), (0.1, ["d"])]
    same(shares_and_texts(page), wanted)
    for shares, because in (("0.5,0.5", "has 2 share(s) for 4 columns"), ("0.4,0.4,0.4,0.4", "add up to 1.600"),
                            ("0.05,0.35,0.3,0.3", "not a share of the width")):
        appf.refuses("doc", "columns", page.id, "--ratios", shares, "--", block.id, because=because)
    same(shares_and_texts(page), wanted)


case(442, "appf doc columns --ratios sets the width of each column of a columns block",
     the_columns_of_a_block_get_their_own_widths)


def a_rollup_shows_as_a_number_a_bar_or_a_ring(page):
    appf = page.appf
    tasks = page.sibling("TC-443 tasks", "grid")
    projects = page.sibling("TC-443 projects", "grid")
    a_select_field(page, tasks, "Status", "To do", "Done")
    appf.run("db", "field", "add", projects, "Tasks", "--type", "relation", "--relation", tasks)
    rollup = ("--type", "rollup", "--through", "Tasks", "--target", "Status")
    appf.run("db", "field", "add", projects, "Done %", *rollup, "--calculate", "percent-value",
             "--option", "Done", "--display", "ring", "--display-color", "grass")

    def look(name="Done %"):
        option = type_options(page, projects)[name]
        return option.get("__rollup_show_as_type__"), option.get("__rollup_show_as_color__")

    same(look(), (2, "text-color-8"))
    need("shown as a ring in grass" in appf.run("db", "fields", projects), appf.run("db", "fields", projects))
    appf.run("db", "field", "set", projects, "Done %", "--display", "bar")
    same(look(), (1, "text-color-8"))
    appf.run("db", "field", "set", projects, "Done %", "--display-color", "default")
    same(look(), (1, "fill-default"))
    appf.refuses("db", "field", "set", projects, "Done %", "--display-color", "nope", because="Unknown color")
    appf.refuses("db", "field", "set", projects, "Tasks", "--display", "bar", because="for a rollup field")
    appf.refuses("db", "field", "set", projects, "Done %", "--show-as", "list", "--display", "ring",
                 because="works out a number")
    same(look(), (1, "fill-default"))
    same(type_options(page, projects)["Done %"]["show_as"], 0)
    appf.run("db", "field", "set", projects, "Done %", "--show-as", "list")
    same(look(), (0, "fill-default"))
    appf.run("db", "field", "set", projects, "Done %", "--show-as", "value", "--display", "number")
    same(look(), (0, "fill-default"))


case(443, "appf shows a rollup as a number, a bar or a ring in a color, as Show as in the menu of the field does",
     a_rollup_shows_as_a_number_a_bar_or_a_ring)


def a_relation_is_limited_to_one_row(page):
    appf = page.appf
    tasks = page.sibling("TC-444 tasks", "grid")
    projects = page.sibling("TC-444 projects", "grid")
    task = {name: new_row(appf, tasks, "--cell", f"Name={name}") for name in ("t1", "t2")}
    project = {name: new_row(appf, projects, "--cell", f"Name={name}") for name in ("p1", "p2", "p3")}
    appf.run("db", "field", "add", tasks, "Project", "--type", "relation", "--relation", projects,
             "--two-way", "--reciprocal-name", "Tasks", "--limit", "one")

    def limits(grid, name):
        option = type_options(page, grid)[name]
        return option["source_limit"], option["target_limit"]

    def linked(grid, rows, name):
        found = {row["id"]: row["cells"] for row in rows_of(appf, grid)}
        titles = {row: title for title, row in {**task, **project}.items()}
        return {title: sorted(titles[one] for one in (found[row].get(name) or {}).get("row_ids") or [])
                for title, row in rows.items()}

    same((limits(tasks, "Project"), limits(projects, "Tasks")), ((1, 0), (0, 1)))
    need("one row only" in appf.run("db", "fields", tasks), appf.run("db", "fields", tasks))
    appf.run("db", "row", "set", tasks, task["t1"], "--cell", "Project=p1")
    appf.refuses("db", "row", "set", tasks, task["t1"], "--cell", "Project=p1,p2", because="takes one row only")
    appf.refuses("db", "row", "add", tasks, "--cell", "Name=t3", "--cell", "Project=p1,p2",
                 because="takes one row only")
    need("t3" not in appf.run("db", "rows", tasks), "a refused row was made")
    same(linked(tasks, task, "Project"), {"t1": ["p1"], "t2": []})
    appf.run("db", "row", "set", projects, project["p2"], "--cell", "Tasks=t1,t2")
    same(linked(tasks, task, "Project"), {"t1": ["p2"], "t2": ["p2"]})
    same(linked(projects, project, "Tasks"), {"p1": [], "p2": ["t1", "t2"], "p3": []})
    appf.run("db", "field", "set", tasks, "Project", "--limit", "none")
    same((limits(tasks, "Project"), limits(projects, "Tasks")), ((0, 0), (0, 0)))
    appf.run("db", "row", "set", tasks, task["t1"], "--cell", "Project=p2,p3")
    appf.run("db", "field", "set", tasks, "Project", "--limit", "one")
    same((limits(tasks, "Project"), limits(projects, "Tasks")), ((1, 0), (0, 1)))
    same(linked(tasks, task, "Project"), {"t1": ["p2", "p3"], "t2": ["p2"]})
    appf.refuses("db", "field", "set", tasks, "Name", "--limit", "one", because="for a relation field")


case(444, "appf limits a relation to one row, as Limit: One page does: a second row is refused, links that are "
     "there stay, and a new link from the other side takes the place of the old one",
     a_relation_is_limited_to_one_row)


def a_media_kind_without_a_source_makes_an_empty_block(page):
    for kind in ("image", "pdf", "video", "audio", "file"):
        page.add(kind)
    same([(block.kind, block.data) for block in page.blocks()],
         [("image", {"url": "", "align": "center"}), ("pdf", {}), ("video", {"url": "", "align": "center"}),
          ("audio", {"url": "", "url_type": "network"}), ("file", {})])
    page.appf.refuses("doc", "add", page.id, "image", "--width", "320", because="--width needs --url")
    page.appf.refuses("doc", "add", page.id, "pdf", "--name", "Report", because="--name needs --url")
    same(len(page.blocks()), 5)


case(445, "appf doc add makes the empty image, PDF, video, audio and file blocks of the / menu",
     a_media_kind_without_a_source_makes_an_empty_block)


def a_date_without_a_time_is_stored_at_a_chosen_moment(page):
    appf = page.appf
    grid = page.sibling("TC-446 grid", "grid")
    appf.run("db", "field", "add", grid, "Due", "--type", "date")
    ends = '{"start":"2025-04-06+08:00","end":"2025-04-08+08:00"}'
    exact = '{"start":"2025-04-06T09:30:00Z","include_time":false}'
    for value, start, end in [
        ("2025-04-06", "2025-04-06T12:00:00", None),
        ("2025-04-06Z", "2025-04-06T00:00:00", None),
        ("2025-04-06+08:00", "2025-04-05T16:00:00", None),
        ("2025-04-06-05:00", "2025-04-06T05:00:00", None),
        (ends, "2025-04-05T16:00:00", "2025-04-07T16:00:00"),
        (exact, "2025-04-06T09:30:00", None),
    ]:
        row = new_row(appf, grid, "--cell", f"Due={value}")
        due = next(one for one in rows_of(appf, grid) if one["id"] == row)["cells"]["Due"]
        same((due["start"], due["include_time"]), (f"{start}+00:00", False))
        same(due.get("end") or None, end and f"{end}+00:00")
        appf.run("db", "row", "set", grid, row, "--cell", "Due=2025-01-01T10:00:00Z")
        appf.run("db", "row", "set", grid, row, "--cell", f"Due={value}")
        due = next(one for one in rows_of(appf, grid) if one["id"] == row)["cells"]["Due"]
        same((due["start"], due["include_time"]), (f"{start}+00:00", False))
    count = len(rows_of(appf, grid))
    appf.refuses("db", "row", "add", grid, "--cell", "Due=2025-04-06+25:00", because="not an ISO 8601")
    same(len(rows_of(appf, grid)), count)


case(446, "appf stores a date that shows no time at the midnight of the zone written after it, or at an exact "
     "moment with include_time false", a_date_without_a_time_is_stored_at_a_chosen_moment)


def append_takes_its_text_as_an_argument(page):
    appf = page.appf
    appf.run("doc", "append", page.id, "A note")
    appf.run("doc", "append", page.id, "- item")
    appf.run("doc", "append", page.id, "-", stdin="from a dash")
    appf.run("doc", "append", page.id, stdin="from the pipe")
    appf.run("doc", "append", page.id, "--file", appf.file("tc447.md", "from a file"))
    appf.run("doc", "append", page.id, "a -> b", "--smart-symbols", "-w", workspace_id(page))
    texts = [("paragraph", "A note"), ("bulleted_list", "item"), ("paragraph", "from a dash"),
             ("paragraph", "from the pipe"), ("paragraph", "from a file"), ("paragraph", "a → b")]
    same([(block.kind, block.text) for block in page.blocks()], texts)
    appf.refuses("doc", "append", page.id, "--content", "old", because="unexpected argument")
    appf.refuses("doc", "append", page.id, "--content=old", because="no --content")
    appf.refuses("doc", "append", page.id, "x", "--file", "tc447.md", because="cannot be used with")
    same(len(page.blocks()), len(texts))


case(447, "appf doc append takes its text as an argument, from standard input or from a file",
     append_takes_its_text_as_an_argument)


def a_filter_takes_any_of_several_options(page):
    appf = page.appf
    for command in (("db", "rows"), ("db", "filter", "add")):
        need("Status is New, Confirmed" in " ".join(appf.run(*command, "--help").split()), command)
    grid = page.sibling("TC-448 grid", "grid")
    a_select_field(page, grid, "Status", "New", "Confirmed", "Fixed", "Gone")
    for status in ("New", "Confirmed", "Fixed"):
        new_row(appf, grid, "--cell", f"Name={status}", "--cell", f"Status={status}")

    def names(*arguments):
        found = json.loads(appf.run("--json", "db", "rows", grid, *arguments))
        return sorted(row["cells"]["Name"] for row in found if row["cells"].get("Name"))

    same(names("--filter", "Status is New, Confirmed"), ["Confirmed", "New"])
    same(names("--filter", "Status is any of New, Confirmed"), ["Confirmed", "New"])
    same(names("--filter", "Status is not any of New, Confirmed"), ["Fixed"])
    appf.refuses("db", "rows", grid, "--filter", "Status is any of New, Nope", because='no option "Nope"')
    appf.run("db", "filter", "add", grid, "Status is Gone")
    appf.run("db", "field", "option", "rm", grid, "Status", "Gone", "--yes")
    listed = appf.run("db", "filter", "list", grid)
    need("Status is (no option: has no effect)" in listed, listed)
    same(names("--as-view"), ["Confirmed", "Fixed", "New"])
    appf.run("db", "filter", "add", grid, "Status is any of New, Fixed")
    listed = appf.run("db", "filter", "list", grid)
    need("Status is New, Fixed" in listed, listed)
    same(names("--as-view"), ["Fixed", "New"])
    tags = page.sibling("TC-448 tags", "grid")
    a_select_field(page, tags, "Tags", "x", "y", "z", kind="multi-select")
    for held in ("x", "x,y", "y", "z"):
        new_row(appf, tags, "--cell", f"Name={held}", "--cell", f"Tags={held}")
    for condition, wanted in (("is any of x, z", ["x", "x,y", "z"]), ("is not any of x, z", ["y"])):
        found = json.loads(appf.run("--json", "db", "rows", tags, "--filter", f"Tags {condition}"))
        same(sorted(row["cells"]["Name"] for row in found if row["cells"].get("Name")), wanted)


case(448, "appf db rows --filter and db filter add take 'is any of' and 'is not any of' with a list of options, "
     "the help shows a list, and db filter list marks a filter with no option",
     a_filter_takes_any_of_several_options)


def replace_blank_fills_a_page_of_blank_lines(page):
    appf = page.appf
    page.append("&nbsp;\n\n&nbsp;")
    blanks = [block.id for block in page.blocks()]
    said = appf.start(("doc", "append", page.id, "## Title"))
    same(said.returncode, 0)
    need("--replace-blank" in said.stderr and " ".join(blanks) in said.stderr, said.stderr)
    same([block.text for block in page.blocks()], ["", "", "Title"])
    other = Page(appf, page.parent, "TC-449 other")
    other.append("&nbsp;\n\n&nbsp;")
    blanks = [block.id for block in other.blocks()]
    said = json.loads(appf.run("--json", "doc", "append", other.id, "## Title", "--replace-blank"))
    same((said["replaced_blank_lines"], "note" in said), (blanks, False))
    same((other.only_block().kind, other.only_block().text), ("heading", "Title"))
    appf.run("doc", "append", page.id, "End", "--replace-blank")
    same([block.text for block in page.blocks()], ["", "", "Title", "End"])


case(449, "appf doc append --replace-blank puts the text in place of the blank lines of a page that holds "
     "nothing else, and without it the command names the option", replace_blank_fills_a_page_of_blank_lines)


def an_empty_line_added_on_purpose_stays(page):
    appf = page.appf
    page.add("text", "")
    page.append("## Title")
    same([(block.kind, block.text) for block in page.blocks()], [("paragraph", ""), ("heading", "Title")])
    twice = Page(appf, page.parent, "TC-450 twice")
    appf.run("doc", "rm-block", twice.id, twice.only_block().id)
    twice.add("text", "")
    twice.add("text", "")
    same([block.text for block in twice.blocks()], ["", ""])
    grid = page.sibling("TC-450 grid", "grid")
    row = new_row(appf, grid, "--cell", "Name=A")
    for new in (page.sibling("TC-450 append"), f"row:{row}"):
        appf.run("doc", "append", new, "## Title")
        listed = json.loads(appf.run("--json", "doc", "blocks", new))["blocks"]
        same([(block["type"], block["preview"]) for block in listed], [("heading", "Title")])
    added = Page(appf, page.parent, "TC-450 add")
    added.add("heading1", "Title")
    same(added.only_block().text, "Title")


case(450, "appf doc append and doc add keep an empty line that was added on purpose, and still fill the empty "
     "paragraph a new page or row body starts with", an_empty_line_added_on_purpose_stays)


def settings_of_one_block_changed_at_the_same_time_are_all_kept(page):
    appf = page.appf
    page.add("table", "--rows", "2", "--cols", "2")
    page.add("callout", "Note")
    table, callout = page.block("simple_table").id, page.block("callout").id
    appf.together(("doc", "table", page.id, "--row-color", "1=lemon", "--", table),
                  ("doc", "table", page.id, "--column-width", "0=200", "--", table),
                  ("doc", "table", page.id, "--header-row", "on", "--", table),
                  ("doc", "block-background", page.id, "--", callout, "rose"),
                  ("doc", "callout-text-color", page.id, "--", callout, "jade"),
                  ("doc", "align", page.id, "--", callout, "right"))
    data = page.block("simple_table").data
    same((data.get("row_colors"), data.get("column_widths"), data.get("enable_header_row")),
         ({"1": "bg-color-5"}, {"0": 200}, True))
    data = page.block("callout").data
    same((data.get("bgColor"), data.get("textColor"), data.get("align")),
         ("appflowy_them_color_tint13", "appflowy_them_color_tint8", "right"))


case(451, "Three commands that change the settings of one block at the same time all keep their change",
     settings_of_one_block_changed_at_the_same_time_are_all_kept)


def an_added_column_is_not_narrower_than_ratios_takes(page):
    page.add("columns", "--count", "2")
    holder = page.block("simple_columns").id
    page.appf.run("doc", "columns", page.id, "--ratios", "0.9,0.1", "--", holder)
    added = json.loads(page.appf.run("--json", "doc", "columns", page.id, "--add", "x", "--", holder))
    shares = [column["ratio"] for column in added["columns"]]
    need(len(shares) == 3 and min(shares) >= 0.1 and abs(sum(shares) - 1) < 1e-9, shares)
    printed = ",".join(f"{share:.3f}" for share in shares)
    page.appf.run("doc", "columns", page.id, "--ratios", printed, "--", holder)


case(452, "appf doc columns never makes a column narrower than --ratios takes",
     an_added_column_is_not_narrower_than_ratios_takes)


def a_filter_date_with_a_zone_is_refused(page):
    shop = Shop(page)
    for date in "2026-12-24+08:00", "2026-12-24Z", "2026-12-24-03:30":
        for condition in "is", "before":
            page.appf.refuses("db", "rows", shop.id, "--filter", f"Due {condition} {date}",
                              because="names a time zone")
    same(shop.names("--filter", "Due is 2026-12-24"), ["Apple"])


case(453, "appf refuses a time zone in a filter date, in every form and in the same words",
     a_filter_date_with_a_zone_is_refused)


def a_day_that_does_not_exist_is_refused(page):
    shop = Shop(page)
    before = shop.values("Due")
    for command in (("row", "add", shop.id, "--cell", "Name=a", "--cell", "Due=2025-02-30"),
                    ("row", "set", shop.id, shop.ids["Pear"], "--cell", "Due=2025-02-30")):
        page.appf.refuses("db", *command, because="not an ISO 8601 date")
    same(shop.values("Due"), before)


case(454, "appf refuses a day that does not exist and writes nothing", a_day_that_does_not_exist_is_refused)


def share_with_the_reader(page, view_id, access):
    page.appf.run("page", "share", "add", view_id, READER, "--access", access)


def a_guest_who_can_edit_writes_to_the_shared_page(page):
    reader, workspace = reader_of(page)
    before = texts(page)
    for access in "view", "comment":
        share_with_the_reader(page, page.id, access)
        reader.refuses("-w", workspace, "doc", "append", page.id, "No", because="not to edit")
        reader.refuses("-w", workspace, "doc", "add", page.id, "heading1", "No", because="not to edit")
        reader.refuses("-w", workspace, "page", "create", page.id, "No", because="not to edit")
    same(texts(page), before)

    share_with_the_reader(page, page.id, "edit")
    name = json.loads(page.appf.run("--json", "page", "info", page.id))["name"]
    reader.run("-w", workspace, "doc", "append", page.id, "By id")
    reader.run("-w", workspace, "doc", "append", name, "By name")
    reader.run("-w", workspace, "doc", "add", page.id, "heading1", "Title")
    same(texts(page), before + ["By id", "By name", "Title"])
    changed = page.block("heading").id
    reader.run("-w", workspace, "doc", "set-text", page.id, "--", changed, "New title")
    same(texts(page), before + ["By id", "By name", "New title"])
    first = reader.run("-w", workspace, "page", "create", page.id, "First").split()[0]
    reader.run("-w", workspace, "page", "create", page.id, "Second", "--after", first)
    under = json.loads(page.appf.run("--json", "page", "info", page.id))["children"]
    same([child["name"] for child in under], ["First", "Second"])

    page.appf.run("page", "lock", page.id)
    for someone in reader, page.appf:
        someone.refuses("-w", workspace, "doc", "append", page.id, "No", because="is locked")
    same(texts(page), before + ["By id", "By name", "New title"])


def a_guest_who_can_edit_writes_to_the_shared_grid(page):
    reader, workspace = reader_of(page)
    shop = Shop(page, "Shared shop")
    share_with_the_reader(page, shop.id, "view")
    reader.refuses("-w", workspace, "db", "row", "add", shop.id, "--cell", "Name=No",
                   because="not allowed to write")
    share_with_the_reader(page, shop.id, "edit")
    reader.run("-w", workspace, "db", "row", "add", shop.id, "--cell", "Name=Fig")
    reader.run("-w", workspace, "db", "row", "set", "Shared shop", shop.ids["Pear"],
               "--cell", "Price=11")
    prices = {row["cells"]["Name"]: row["cells"]["Price"] for row in shop.rows()}
    same((sorted(prices), prices["Pear"]), (["Apple", "Fig", "Pear", "Plum"], "11"))


def a_guest_who_can_edit_writes(page):
    a_guest_who_can_edit_writes_to_the_shared_page(page)
    page.appf.run("page", "unlock", page.id)
    a_guest_who_can_edit_writes_to_the_shared_grid(page)


case(455, "A guest who can edit a shared page or grid writes to it; one who can only view it, or a locked "
          "page, is refused", a_guest_who_can_edit_writes)


def an_empty_path_is_refused(page):
    for command in (("doc", "get", ""), ("doc", "append", "", "x"), ("page", "trash", ""), ("ls", "")):
        page.appf.refuses(*command, because="The path is empty")
    page.appf.refuses("doc", "get", "/", because="is the workspace itself")


def an_icon_name_the_web_app_does_not_have_is_refused(page):
    name = "interface_essential/nope"
    page.add("callout", "Note", "--icon", "💡")
    before = page.block("callout")
    for command in (("doc", "add", page.id, "callout", "Hi", "--icon", name),
                    ("doc", "callout-icon", page.id, before.id, "--icon", name),
                    ("page", "icon", page.id, "--icon", name),
                    ("space", "icon", SPACE, name),
                    ("space", "create", "TC-457 nope", "--icon", name)):
        page.appf.refuses(*command, because="The web app has no icon named")
    same([block.kind for block in page.blocks()], ["callout"])
    holds(page.block("callout"), "Note", {"icon": "💡", "icon_type": "emoji"})
    same(icon(page), (None, ""))
    need("TC-457 nope" not in page.appf.run("space", "list"), "the space was made")


case(456, "appf refuses an empty page path with a message that says so", an_empty_path_is_refused)
case(457, "appf refuses an icon name that the web app does not have, before it writes anything",
     an_icon_name_the_web_app_does_not_have_is_refused)


@contextlib.contextmanager
def refusing_server(appf, refused, after_the_work=False):
    """Gives a way to start `appf` against a proxy in front of the server. `refused` gets the method
    and the path of a request, and gives the status and the JSON to answer with, or None to pass the
    request on. With `after_the_work` the server does what the request asks before the refusal."""
    server = appf.server

    class Handler(http.server.BaseHTTPRequestHandler):
        def answer(self):
            body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
            canned = refused(self.command, self.path)
            if canned and not after_the_work:
                status, headers, content = canned[0], {"Content-Type": "application/json"}, \
                    json.dumps(canned[1]).encode()
            else:
                headers = {name: value for name, value in self.headers.items()
                           if name.lower() not in ("host", "connection", "accept-encoding")}
                request = urllib.request.Request(server.url + self.path, data=body or None,
                                                 headers=headers, method=self.command)
                try:
                    with urllib.request.urlopen(request, timeout=60) as response:
                        status, headers, content = response.status, response.headers, response.read()
                except urllib.error.HTTPError as error:
                    status, headers, content = error.code, error.headers, error.read()
                if canned:
                    status, headers, content = canned[0], {"Content-Type": "application/json"}, \
                        json.dumps(canned[1]).encode()
            self.send_response(status)
            for name, value in headers.items():
                if name.lower() not in ("transfer-encoding", "connection", "content-length", "date", "server"):
                    self.send_header(name, value)
            self.send_header("Content-Length", str(len(content)))
            self.end_headers()
            self.wfile.write(content)

        do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = answer

        def log_message(self, *_):
            pass

    proxy = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=proxy.serve_forever, daemon=True).start()
    try:
        yield lambda *arguments: appf.start(
            ("--base-url", f"http://127.0.0.1:{proxy.server_port}", *arguments))
    finally:
        proxy.shutdown()
        proxy.server_close()


def a_refused_body_sends_the_user_to_the_app(page):
    shop = Shop(page)
    refused = {"code": -5, "message": "bounded fresh collab read rejected: scan_time_budget"}
    with refusing_server(page.appf, lambda method, path: (
            (200, refused) if path.endswith("/row-document") else None)) as start:
        result = start("doc", "append", f"row:{shop.ids['Apple']}", "x")
    need(result.returncode == 1 and "scan_time_budget" in result.stderr, result.stderr)
    if "Open the row once in the app" not in result.stderr:
        raise GapClosed(result.stderr.strip())


case(458, "The message for a busy server says to try again", a_refused_body_sends_the_user_to_the_app,
     FAIL, gap="BUG-130")
case(459, "appf turns ___ into a divider", underscore_divider)


def save_gives_the_new_page_id_as_page_create_does(page):
    saved = json.loads(page.appf.run("--json", "save", page.id, "Saved", "--content", "x"))
    made = json.loads(page.appf.run("--json", "page", "create", page.id, "Made"))
    same(saved["view_id"], saved["page"]["view_id"])
    for answer, name in (saved, "Saved"), (made, "Made"):
        same(json.loads(page.appf.run("--json", "page", "info", answer["view_id"]))["name"], name)


case(460, "appf save gives the id of the new page as view_id, as page create does",
     save_gives_the_new_page_id_as_page_create_does)


def an_import_whose_page_cannot_be_read_prints_another_id(page):
    fruit = page.appf.file("tc461.csv", FRUIT)
    with refusing_server(page.appf, lambda method, path: (
            (200, {"code": -5, "message": "admission_capacity"})
            if method == "GET" and "/page-view/" in path else None)) as start:
        result = start("--json", "import", page.id, fruit)
    pages = [view["view_id"] for view in json.loads(page.appf.run("--json", "ls", page.id))]
    same(len(pages), 1)
    if result.returncode or pages[0] in result.stdout:
        raise GapClosed(result.stderr.strip() or "the id of the page was printed")


case(461, "A CSV import prints the id of the new page, or says that it could not read it",
     an_import_whose_page_cannot_be_read_prints_another_id, FAIL, gap="BUG-133")


def the_workspace_is_no_page(page):
    for command in (("page", "info"), ("page", "share", "list"), ("page", "share", "link"),
                    ("file", "ls"), ("doc", "get")):
        page.appf.refuses(*command, "/", because="is the workspace itself")


case(462, "appf refuses / in every command that needs a page, and says that it is the workspace",
     the_workspace_is_no_page)


def a_guest_who_can_comment_comments_on_text(page):
    page.append("Some words here")
    block = page.only_block()
    reader, workspace = reader_of(page)
    share_with_the_reader(page, page.id, "comment")
    before = texts(page)
    made = json.loads(reader.run("--json", "-w", workspace, "doc", "comment", "add", page.id, block.id,
                                 "Note", "--on", "words"))
    shown = page.appf.run("doc", "comment", "list", page.id)
    need(made["comment_id"] in shown and "words" in shown, shown)
    same(texts(page), before)
    reader.run("-w", workspace, "doc", "comment", "delete", page.id, made["comment_id"])
    need(made["comment_id"] not in page.appf.run("doc", "comment", "list", page.id), "it is still there")


case(463, "A guest who can only comment puts a comment on text, and deletes it",
     a_guest_who_can_comment_comments_on_text)


def a_guest_without_full_access_copies_no_view(page):
    reader, workspace = reader_of(page)
    grid = page.sibling("Shared grid", "grid")
    view = first_tab(page.appf, grid)
    for access in "view", "edit":
        share_with_the_reader(page, grid, access)
        for named in grid, view:
            reader.refuses("-w", workspace, "db", "view", "duplicate", named,
                           because="does not allow you to copy its views. No copy was made.")
        same(listed_tabs(page, grid), [view])
    share_with_the_reader(page, grid, "full")
    copy = reader.run("-w", workspace, "db", "view", "duplicate", view)
    same(listed_tabs(page, grid), [copy, view])


case(464, "A guest without full access to a shared grid gets no copy of its view, and is told why",
     a_guest_without_full_access_copies_no_view)


def a_comment_and_its_mark_go_together(page):
    page.append("Some words here")
    block = page.only_block()
    reader, workspace = reader_of(page)
    share_with_the_reader(page, page.id, "edit")
    made = json.loads(reader.run("--json", "-w", workspace, "doc", "comment", "add", page.id, block.id,
                                 "Note", "--on", "words"))["comment_id"]
    page.appf.refuses("doc", "set-text", page.id, block.id, "New words", because="--replace-all")
    share_with_the_reader(page, page.id, "comment")
    reader.run("-w", workspace, "doc", "comment", "delete", page.id, made)
    need(made not in page.appf.run("doc", "comment", "list", page.id, "--show", "all"), "it is still there")
    page.appf.run("doc", "set-text", page.id, block.id, "New words")


case(465, "A guest who can no longer edit deletes their comment, and its mark on the text goes too",
     a_comment_and_its_mark_go_together)


def a_comment_that_stays_on_the_server_is_named(page):
    page.append("Some words here")
    block = page.only_block()
    reader, workspace = reader_of(page)
    share_with_the_reader(page, page.id, "comment")

    def refused(method, path):
        if path.endswith("/inline-comment/anchor"):
            return 200, {"code": 1012, "message": "no mark for you"}
        if method == "DELETE" and path.endswith("/inline-comment"):
            return 500, {"code": -1, "message": "no delete for you"}
        return None

    with refusing_server(reader, refused) as start:
        result = start("-w", workspace, "doc", "comment", "add", page.id, block.id, "Note")
    need(result.returncode == 1 and "is still on the server" in result.stderr, result.stderr)
    need("was deleted again" not in result.stderr, result.stderr)
    comment = result.stderr.split("So comment ")[1].split()[0]
    reader.run("-w", workspace, "doc", "comment", "delete", page.id, comment)


case(466, "appf names the comment that stays on the server when the mark and the delete are both refused",
     a_comment_that_stays_on_the_server_is_named)


def a_day_that_does_not_exist_becomes_another_day(page):
    grid = page.sibling("Days", "grid")
    page.appf.run("db", "field", "add", grid, "When", "--type", "text")
    for day in "2025-02-30", "2025-02-20":
        page.appf.run("db", "row", "add", grid, "--cell", f"Name={day}", "--cell", f"When={day}")
    page.appf.run("db", "field", "type", grid, "When", "date")
    shown = page.appf.run("--json", "db", "rows", grid)
    need("2025-02-20" in shown, shown)
    if "2025-03-02" not in shown:
        raise GapClosed(shown)
    page.appf.run("db", "field", "type", grid, "When", "text")
    same(page.appf.run("db", "rows", grid).count("2025-02-30"), 2)


case(467, "A text that is no real day is an empty cell when its field becomes a date",
     a_day_that_does_not_exist_becomes_another_day, FAIL, gap="BUG-142")


def trash_refuses_what_is_no_page(page):
    grid = page.appf.create(page.id, "Grid", "grid")
    database = json.loads(page.appf.run("--json", "page", "info", grid))["extra"]["database_id"]
    before = json.loads(page.appf.run("--json", "ls", page.id))
    page.appf.refuses("page", "trash", database, because="is the id of a database, not of a page")
    page.appf.refuses("page", "trash", str(uuid.uuid4()), because="Nothing was moved to the trash")
    same([child["view_id"] for child in json.loads(page.appf.run("--json", "ls", page.id))],
         [child["view_id"] for child in before])
    child = page.appf.create(grid, "Child")
    page.appf.run("page", "trash", grid)
    same(json.loads(page.appf.run("--json", "ls", page.id)), [])
    page.appf.refuses("page", "trash", grid, because="is already in the trash")
    page.appf.refuses("page", "trash", child, because="inside a page that is in the trash")
    page.appf.run("page", "restore", grid)


case(468, "appf page trash refuses an id that is no page, and names the view of a database",
     trash_refuses_what_is_no_page)


def a_page_does_not_go_into_a_page_inside_it(page):
    child = page.appf.create(page.id, "Child")
    grandchild = page.appf.create(child, "Grandchild")
    for below in child, grandchild:
        page.appf.refuses("page", "move", page.id, below,
                          because="a page cannot go into a page inside it. Nothing was changed.")
    same([one["view_id"] for one in json.loads(page.appf.run("--json", "ls", page.id))], [child])
    same([one["view_id"] for one in json.loads(page.appf.run("--json", "ls", child))], [grandchild])
    page.appf.run("page", "move", grandchild, page.id)
    same([one["view_id"] for one in json.loads(page.appf.run("--json", "ls", page.id))], [grandchild, child])


case(469, "appf refuses to move a page into a page inside it", a_page_does_not_go_into_a_page_inside_it)


def pairs_of_parentheses_belong_to_the_address(page):
    plan = page.appf.create(page.id, "Plan (old)")
    above, own = (json.loads(page.appf.run("--json", "page", "info", view))["name"]
                  for view in (page.parent, page.id))
    page.append("See [F](https://en.wikipedia.org/wiki/Function_(mathematics)) now")
    page.append("[G](<https://example.com/a_(b)>) end")
    page.append("![pic](https://example.com/shot_(1).png)")
    page.append(f"See @[x](General/{above}/{own}/Plan (old)) end")
    page.append("(see [a](https://example.com/u(v) and [b](https://example.com/w))")
    link, angled, picture, mention, two = page.blocks()
    same(two.text, "(see a and b)")
    same((link.text, angled.text), ("See F now", "G end"))
    same((picture.kind, picture.data["url"]), ("image", "https://example.com/shot_(1).png"))
    need(mention.text.endswith(" end") and ")" not in mention.text, mention)
    shown = page.markdown().replace("%28", "(").replace("%29", ")")
    for address in "/Function_(mathematics))", "/a_(b))", "/shot_(1).png)", plan:
        need(address in shown, shown)


def a_tilde_fence_makes_a_code_block(page):
    page.append("before\n\n~~~js\nlet a = 1\n```\n~~~\n\nafter")
    before, code, after = page.blocks()
    same((before.text, code.kind, code.text, code.data.get("language"), after.text),
         ("before", "code", "let a = 1\n```", "js", "after"))


def a_backslash_at_the_end_of_a_line_breaks_it(page):
    page.append("first line\\\nsecond line")
    same(page.only_block().text, "first line\nsecond line")


def a_linked_view_that_was_made_is_not_named(page):
    source = page.sibling("Source", "grid")
    with refusing_server(page.appf, lambda method, path: (
            (200, {"code": 1017, "message": "Internal server error"})
            if method == "POST" and path.endswith("/database-view") else None), after_the_work=True) as start:
        result = start("doc", "add", page.id, "linked-grid", "--db", source)
    need(result.returncode == 1, "the refusal of the server was not told")
    left = json.loads(page.appf.run("--json", "ls", page.id))
    if not left or "Nothing was added" not in result.stderr:
        raise GapClosed(result.stderr.strip())


case(470, "appf reads pairs of parentheses in the address of a link, a picture and a mention",
     pairs_of_parentheses_belong_to_the_address)
case(471, "When a linked view cannot be made for sure, appf says that it may exist",
     a_linked_view_that_was_made_is_not_named, FAIL, gap="BUG-146")
case(472, "appf turns a ~~~ fence into a code block", a_tilde_fence_makes_a_code_block)
case(473, "appf turns a backslash at the end of a line into a line break",
     a_backslash_at_the_end_of_a_line_breaks_it)


def groups_shown(page, view):
    answer = json.loads(page.appf.run("--json", "db", "view", "group", view))
    return {group["name"]: group["visible"] for group in answer["groups"]}


def a_number_range_is_hidden_by_its_name(page):
    grid = page.sibling("Prices", "grid")
    page.appf.run("db", "field", "add", grid, "Price", "--type", "number")
    page.appf.run("db", "view", "group", grid, "--by", "Price")
    names = set(groups_shown(page, grid))
    page.appf.refuses("db", "view", "group", grid, "--hide", "Nmber 5", because="This view has no group")
    page.appf.refuses("db", "view", "group", grid, "--show", "nothing", because="This view has no group")
    page.appf.run("db", "view", "group", grid, "--hide", "10-20")
    shown = groups_shown(page, grid)
    same((set(shown), [name for name, visible in shown.items() if not visible]), (names, ["10–<20"]))
    page.appf.run("db", "view", "group", grid, "--show", "10-<20")
    need(all(groups_shown(page, grid).values()), "the range is still hidden")


case(474, "appf finds a number range typed with a plain hyphen, and refuses a range the view does not have",
     a_number_range_is_hidden_by_its_name)


def a_page_does_not_go_into_or_after_itself(page):
    child = page.appf.create(page.id, "Child")
    page.appf.refuses("page", "move", child, page.id, "--after", child,
                      because="A page cannot go after itself. Nothing was changed.")
    page.appf.refuses("page", "move", child, child,
                      because="A page cannot go into itself. Nothing was changed.")


case(475, "appf refuses to move a page into itself or after itself", a_page_does_not_go_into_or_after_itself)


def a_row_named_by_its_title_is_refused(page):
    shop = Shop(page)
    for command in (("icon", shop.id, "Apple", "🚀"), ("favorite", shop.id, "Apple"), ("comment", "list", shop.id, "Apple"),
                    ("comment", "add", shop.id, "Apple", "x")):
        page.appf.refuses("db", "row", *command, because="'Apple' is not a row id")


case(476, "appf db row icon and comment say that a row is named by its id, not by its title",
     a_row_named_by_its_title_is_refused)


def an_unknown_field_lists_the_fields_as_the_grid_shows_them(page):
    grid = page.sibling("Order", "grid")
    for name in "Zebra", "Apple", "Mango":
        page.appf.run("db", "field", "add", grid, name, "--type", "text")
    names = [field["name"] for field in json.loads(page.appf.run("--json", "db", "fields", grid))]
    listed = ", ".join(f'"{name}"' for name in names)
    need(names != [names[0], *sorted(names[1:])], f"the grid shows its fields by the alphabet: {names}")
    for command in (("db", "sort", "add", grid, "Nope"), ("db", "filter", "add", grid, "Nope is 1"),
                    ("db", "view", "group", grid, "--by", "Nope"), ("db", "rows", grid, "--sort", "Nope")):
        page.appf.refuses(*command, because=listed)


case(477, "appf lists the fields in the order of the grid when a sort, a filter or a grouping names none of them",
     an_unknown_field_lists_the_fields_as_the_grid_shows_them)


def an_import_during_a_restore_is_not_tried_again(page):
    fruit = page.appf.file("tc478.csv", FRUIT)
    asked = []

    def refused(method, path):
        if method != "POST" or not path.endswith("/database/import/csv"):
            return None
        asked.append(path)
        return (200, {"code": -1, "message": "collab restore is already in progress for workspace X"}) \
            if len(asked) == 1 else None

    with refusing_server(page.appf, refused) as start:
        result = start("import", page.id, fruit)
    if result.returncode == 0:
        raise GapClosed("the import was tried again")
    need("restore is already in progress" in result.stderr, result.stderr)
    same((len(asked), json.loads(page.appf.run("--json", "ls", page.id))), (1, []))


case(478, "A CSV import tries again when the server is busy with the workspace",
     an_import_during_a_restore_is_not_tried_again, FAIL, gap="BUG-153")


def subpages_in_the_trash_are_not_counted(page):
    child = page.appf.create(page.id, "Child")
    same(page_children_line(page), "1")
    page.appf.run("page", "trash", child)
    same(page_children_line(page), "0")
    answer = json.loads(page.appf.run("--json", "page", "info", page.id))
    same((answer["children"], answer["has_children"]), ([], False))


def page_children_line(page):
    lines = page.appf.run("page", "info", page.id).splitlines()
    return next(line.split(":")[1].strip() for line in lines if line.startswith("children:"))


case(479, "appf page info does not count subpages that are in the trash", subpages_in_the_trash_are_not_counted)
