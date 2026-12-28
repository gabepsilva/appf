"""The AppFlowy web app in a browser without a window, used the way a person does."""

from playwright.sync_api import expect, sync_playwright

WIDTH, HEIGHT = 1280, 1000
SPACE_FOR_HELP = 80
PATIENCE = 30_000
LOADING = ".animate-pulse, .animate-spin, .MuiSkeleton-root, [data-testid$=skeleton], [role=progressbar]"


class WebApp:
    """The web app of a throwaway server, with the test user signed in."""

    def __init__(self, server, workspace, browser=None):
        self.address = f"{server.url}/app/{workspace}"
        self.playwright = sync_playwright().start()
        self.browser = self.playwright.chromium.launch(executable_path=browser)
        self.window = self.browser.new_context(
            viewport={"width": WIDTH, "height": HEIGHT}, color_scheme="light",
            locale="en-US", timezone_id="UTC", reduced_motion="reduce",
        )
        self.window.set_default_timeout(PATIENCE)
        expect.set_options(timeout=PATIENCE)
        self.sign_in(server)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.browser.close()
        self.playwright.stop()

    def sign_in(self, server):
        tab = self.window.new_page()
        tab.goto(f"{server.url}/login")
        tab.get_by_placeholder("Please enter your email address").fill(server.email)
        tab.get_by_text("Continue with password").click()
        tab.locator("input[type=password]").fill(server.password)
        tab.keyboard.press("Enter")
        tab.wait_for_url("**/app/**", timeout=60_000)
        tab.close()

    def open(self, page_id):
        return WebPage(self.window.new_page(), self.address, page_id)


class WebPage:
    """One document, open in the web app."""

    def __init__(self, tab, address, page_id):
        self.tab = tab
        self.tab.goto(f"{address}/{page_id}")
        self.title = tab.locator(f"#editor-title-{page_id}")
        self.text = tab.locator(f"#editor-{page_id}")
        expect(self.text).to_be_visible(timeout=60_000)
        tab.wait_for_load_state("networkidle")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.tab.close()

    def menu(self, item):
        """Picks an item of the "/" menu."""
        if not self.text.evaluate("editor => editor.contains(document.activeElement)"):
            self.text.click()
        self.tab.keyboard.type("/")
        self.tab.get_by_test_id(f"slash-menu-{item}").click()
        expect(self.tab.get_by_test_id("slash-panel")).to_be_hidden()

    def type(self, text):
        self.tab.keyboard.type(text, delay=15)

    def press(self, key):
        self.tab.keyboard.press(key)

    def upload(self, *files):
        self.tab.locator("input[type=file]").last.set_input_files(files)

    def button(self, name):
        self.tab.get_by_role("button", name=name, exact=True).click()

    def close_window(self):
        """Closes the window that shows a new subpage or database."""
        window = self.tab.locator(".MuiDialog-paper")
        expect(window.locator("[id^=editor-title-]")).to_be_focused()
        self.press("Escape")
        expect(window).to_be_hidden()

    def pick_emoji(self, name, emoji):
        """Picks an emoji in the open emoji window."""
        self.tab.get_by_role("tabpanel").get_by_placeholder("Search").fill(name)
        self.tab.get_by_role("tabpanel").get_by_text(emoji, exact=True).click()

    def pick_language(self, name):
        """Sets the language of the code block."""
        self.text.locator("[data-block-type=code]").hover()
        self.tab.get_by_label("Language: Auto").click()
        languages = self.tab.get_by_test_id("code-language-menu")
        languages.locator("input").fill(name)
        languages.get_by_text(name, exact=True).click()

    def picture(self, path):
        """Saves what a reader sees: the title and the text, fully loaded, without the pointer and the caret."""
        self.tab.reload()
        expect(self.text).to_be_visible(timeout=60_000)
        self.tab.mouse.move(WIDTH - 1, HEIGHT - 1)
        self.tab.wait_for_load_state("networkidle")
        before, now = None, self.screenshot(path)
        while now != before:
            expect(self.text.locator(LOADING)).to_have_count(0)
            self.tab.wait_for_timeout(1_000)
            before, now = now, self.screenshot(path)

    def screenshot(self, path):
        title, text = self.title.bounding_box(), self.text.bounding_box()
        top = title["y"] - 20
        return self.tab.screenshot(
            path=path, caret="hide", animations="disabled",
            clip={"x": text["x"], "y": top, "width": text["width"], "height": HEIGHT - top - SPACE_FOR_HELP},
        )
