"""The same thing made twice: once in the web app by hand, once by `appf`.

A pair has the number of its test case. The steps on both sides must give the same
picture and the same stored data. A pair that cannot do that says in `known` what differs and why:
ALLOWED when the feature is the same, GAP when `appf` does not yet do what the web app does.
"""

SAME, ALLOWED, GAP, DIFFERENT = "Same", "Allowed", "Gap", "Different"
PAIRS = []

SITE = "https://example.com/"


class Known:
    """A difference that is expected. `data` names the keys of a block that may differ."""

    def __init__(self, result, reason, data=(), picture=False):
        self.result = result
        self.reason = reason
        self.data = set(data)
        self.picture = picture


class Pair:
    def __init__(self, number, title, web, appf, known=None):
        self.id = f"TC-{number:03}"
        self.title = title
        self.web = web
        self.appf = appf
        self.known = known


def pair(number, title, web, appf, known=None):
    PAIRS.append(Pair(number, title, web, appf, known))


# Steps for the web app. Each one gets the open page and the things that both sides use.


def menu(item, text=""):
    def steps(page, _):
        page.menu(item)
        page.type(text)
    return steps


def menu_and_button(item, text, button):
    def steps(page, _):
        page.menu(item)
        page.type(text)
        page.button(button)
    return steps


def ticked_todo(page, _):
    page.menu("todoList")
    page.type("Task")
    page.text.locator("[data-block-type=todo_list] .text-block-icon").click()


def callout_with_icon(page, _):
    page.menu("callout")
    page.type("Note")
    page.tab.get_by_test_id("callout-icon-button").click()
    page.tab.get_by_test_id("icon-popover-tab-emoji").click()
    page.pick_emoji("bulb", "💡")


def text_with_emoji(page, _):
    page.menu("text")
    page.type("Done ")
    page.menu("emoji")
    page.pick_emoji("party popper", "🎉")


def upload(item, file="photo"):
    def steps(page, things):
        page.menu(item)
        page.upload(getattr(things, file))
    return steps


def code_in_rust(page, _):
    page.menu("code")
    page.type("let a = 1;")
    page.pick_language("Rust")


def today(page, _):
    page.menu("dateOrReminder")
    page.tab.get_by_test_id("mention-panel").get_by_text("Today", exact=True).click()


def new_page(item):
    def steps(page, _):
        page.menu(item)
        page.close_window()
    return steps


def linked(item):
    def steps(page, things):
        page.menu(item)
        page.type(things.database_name)
        page.tab.get_by_test_id("linked-database-option").get_by_text(things.database_name, exact=True).click()
    return steps


# Steps for `appf`: the arguments of `appf doc add PAGE`.


def add(*arguments):
    return lambda page, _: page.add(*arguments)


def add_table(page, _):
    page.add("table", "--rows", "2", "--cols", "2")
    page.add("text", "")


def add_file(kind, file="photo"):
    return lambda page, things: page.add(kind, "--file", getattr(things, file))


def add_linked(kind):
    return lambda page, things: page.add(kind, "--db", things.database)


def add_linked_by_id(page, things):
    page.add("linked-grid", "--db", things.view_id)


pair(4, "Text", menu("text", "Hello"), add("text", "Hello"))
pair(5, "Heading 1", menu("heading1", "Title"), add("heading1", "Title"))
pair(6, "Heading 2", menu("heading2", "Title"), add("heading2", "Title"))
pair(7, "Heading 3", menu("heading3", "Title"), add("heading3", "Title"))
pair(8, "Bulleted list", menu("bulletedList", "Item"), add("bulleted-list", "Item"))
pair(9, "Numbered list", menu("numberedList", "Item"), add("numbered-list", "Item"))
pair(10, "Ticked to-do", ticked_todo, add("todo", "Task", "--checked"))
pair(11, "Divider", menu("divider"), add("divider"))
pair(12, "Quote", menu("quote", "Text"), add("quote", "Text"))
pair(14, "Subpage", new_page("document"), add("sub-page"), Known(
    ALLOWED, "appf names the new page \"Untitled\", the web app leaves its name empty", data=["markdown"]))
pair(15, "Empty table", menu("simpleTable"), add_table)
pair(16, "Callout with a chosen icon", callout_with_icon, add("callout", "Note", "--icon", "💡"), Known(
    ALLOWED, "the web app also notes the version of the block", data=["version"]))
pair(17, "Toggle list", menu("toggleList", "Title"), add("toggle-list", "Title"))
pair(18, "Toggle heading 1", menu("toggleHeading1", "Title"), add("toggle-heading1", "Title"))
pair(19, "Toggle heading 2", menu("toggleHeading2", "Title"), add("toggle-heading2", "Title"))
pair(20, "Toggle heading 3", menu("toggleHeading3", "Title"), add("toggle-heading3", "Title"))
pair(21, "Image from a file", upload("image"), add_file("image"), Known(
    ALLOWED, "the web app also notes the name and the source of the image, and another type for it",
    data=["image_type", "name", "source"]))
pair(23, "Video from a file", upload("video", "film"), add_file("video", "film"), Known(
    ALLOWED, "the web app also notes the size, the length and the position of the video",
    data=["align", "duration_in_second", "height", "width"]))
pair(27, "Web bookmark", menu_and_button("bookmark", SITE, "Create bookmark"), add("bookmark", "--url", SITE))
pair(28, "File", upload("file"), add_file("file"))
pair(29, "Grid", new_page("grid"), add("grid", "--name", "New Database"))
pair(30, "Linked grid", linked("linkedGrid"), add_linked("linked-grid"))
pair(31, "Kanban board", new_page("board"), add("board", "--name", "New Database"), Known(
    ALLOWED, "the options of the status have other colours", picture=True))
pair(32, "Linked Kanban board", linked("linkedKanban"), add_linked("linked-board"))
pair(33, "Calendar", new_page("calendar"), add("calendar", "--name", "New Database"))
pair(34, "Linked calendar", linked("linkedCalendar"), add_linked("linked-calendar"))
pair(35, "Timeline", new_page("timeline"), add("timeline"))
pair(36, "Linked timeline", linked("linkedTimeline"), add_linked("linked-timeline"))
pair(37, "Dashboard", new_page("dashboard"), add("dashboard"))
pair(38, "Linked dashboard", linked("linkedDashboard"), add_linked("linked-dashboard"))
pair(39, "List", new_page("list"), add("list"))
pair(40, "Linked list", linked("linkedList"), add_linked("linked-list"))
pair(41, "Gallery database", new_page("databaseGallery"), add("gallery-database"))
pair(42, "Linked gallery", linked("linkedGallery"), add_linked("linked-gallery"))
pair(43, "Feed", new_page("feed"), add("feed"))
pair(44, "Linked feed", linked("linkedFeed"), add_linked("linked-feed"))
pair(45, "Chart", new_page("chart"), add("chart"))
pair(46, "Linked chart", linked("linkedChart"), add_linked("linked-chart"))
pair(47, "Table of contents", menu("outline"), add("outline"))
pair(48, "Block equation", menu_and_button("math", "E=mc^2", "Insert"), add("math", "E=mc^2"))
pair(49, "Code with a language", code_in_rust, add("code", "let a = 1;", "--language", "rust"))
pair(50, "Mermaid diagram", menu("mermaid"), add("mermaid", "graph TD\n  Mermaid --> Diagram"))
pair(51, "Inline equation", menu_and_button("inlineMath", "a^2", "Done"), add("inline-math", "--formula", "a^2"))
pair(52, "Emoji in a text", text_with_emoji, add("text", "Done 🎉"))
pair(53, "Date of today", today, add("date"), Known(
    ALLOWED, "the character that holds the place of the date is another one", data=["text"]))
pair(111, "Linked grid, the database by its id", linked("linkedGrid"), add_linked_by_id, Known(
    GAP, "appf names the view after the first view of the database, the web app after the database",
    data=["markdown"], picture=True))
