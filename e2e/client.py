"""Runs `appf` the way a person does, and reads the pages back."""

import json
import os
import re
import secrets
import subprocess
from concurrent.futures import ThreadPoolExecutor


class Broken(Exception):
    """`appf` does not do what the case says."""


class GapClosed(Exception):
    """`appf` now accepts something that the case expects it to refuse."""


def need(condition, message):
    if not condition:
        raise Broken(str(message))


class Appf:
    """The binary under test, with its own settings folder and only the test user's sign-in."""

    def __init__(self, binary, server, folder, email=None, password=None):
        self.binary = binary
        self.server = server
        self.folder = folder
        self.others = {}
        home = os.path.join(folder, f"home-{email}" if email else "home")
        os.mkdir(home)
        self.environment = {
            "PATH": os.environ["PATH"],
            "HOME": home,
            "APPFLOWY_BASE_URL": server.url,
            "APPFLOWY_EMAIL": email or server.email,
            "APPFLOWY_PASSWORD": password or server.password,
        }

    def someone_else(self, email):
        """`appf` signed in as another user of the same server, who is made on first use."""
        if email not in self.others:
            password = secrets.token_hex(16)
            self.server.sign_up(email, password)
            self.others[email] = Appf(self.binary, self.server, self.folder, email, password)
        return self.others[email]

    def run(self, *arguments, stdin=None):
        result = self.start(arguments, stdin)
        need(result.returncode == 0, f"appf {' '.join(arguments[:2])}: {result.stderr.strip()}")
        return result.stdout.strip()

    def together(self, *commands):
        with ThreadPoolExecutor(max_workers=len(commands)) as pool:
            results = list(pool.map(self.start, commands))
        for arguments, result in zip(commands, results):
            need(result.returncode == 0, f"appf {' '.join(arguments[:2])}: {result.stderr.strip()}")

    def refuses(self, *arguments, because):
        result = self.start(arguments)
        if result.returncode == 0:
            raise GapClosed(f"accepted: appf {' '.join(arguments)}")
        need(because in result.stderr, f"refused for another reason: {result.stderr.strip()}")

    def start(self, arguments, stdin=None):
        return subprocess.run(
            [self.binary, *arguments], input=stdin or "", text=True, capture_output=True,
            env=self.environment, cwd=self.folder, timeout=120,
        )

    def create(self, parent, name, layout="document"):
        return self.run("page", "create", parent, name, "--layout", layout).split()[0]

    def file(self, name, content):
        """Writes a local file for a command to read. Returns its path."""
        path = os.path.join(self.folder, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as file:
            file.write(content if isinstance(content, bytes) else content.encode())
        return path

    def vocabulary(self, *scope):
        """Every word in the names of the commands, options and block kinds under `scope`."""
        help_text = self.run(*scope, "--help")
        commands = re.findall(r"^  ([a-z]\S*)", section(help_text, "Commands:"), re.MULTILINE)
        options = re.findall(r"--([a-z0-9-]+)", section(help_text, "Options:"))
        kinds = re.findall(r"^ +- ([a-z0-9-]+):", help_text, re.MULTILINE)
        words = {word for name in (*commands, *options, *kinds) for word in name.split("-")}
        for command in commands:
            if command != "help":
                words |= self.vocabulary(*scope, command)
        return words


def section(help_text, heading):
    """The lines under a heading of the help, up to the next line that is not indented."""
    match = re.search(rf"^{heading}\n((?:(?: .*)?\n)*)", help_text + "\n", re.MULTILINE)
    return match.group(1) if match else ""


class Page:
    """One new, empty page for one test case."""

    def __init__(self, appf, parent, name):
        self.appf = appf
        self.parent = parent
        self.id = appf.create(parent, name)

    def sibling(self, name, layout="document"):
        return self.appf.create(self.parent, name, layout)

    def add(self, *arguments):
        self.appf.run("doc", "add", self.id, *arguments)

    def append(self, markdown):
        self.appf.run("doc", "append", self.id, "--", markdown)

    def markdown(self):
        return self.appf.run("doc", "get", self.id)

    def look(self):
        """The icon and the cover of the page, when it has them, and whether it is a favorite."""
        view = json.loads(self.appf.run("--json", "page", "info", self.id))
        icon = view.get("icon") or {}
        cover = (view.get("extra") or {}).get("cover") or {}
        return {"icon": icon if icon.get("value") else None,
                "cover": cover if cover.get("value") else None,
                "favorite": bool(view.get("is_favorite"))}

    def blocks(self):
        """Every block of the page in reading order, with its depth."""
        answer = json.loads(self.appf.run("--json", "doc", "get", "--format", "json", self.id))
        document = answer["collab"]["document"]
        children, texts = document["meta"]["children_map"], document["meta"]["text_map"]
        found = []

        def walk(block_id, depth):
            for child_id in children.get(document["blocks"][block_id]["children"], []):
                need(child_id in document["blocks"], f"block {child_id} is missing")
                block = document["blocks"][child_id]
                found.append(Block(child_id, block, texts.get(block.get("external_id")) or "", depth))
                walk(child_id, depth + 1)

        walk(document["page_id"], 0)
        return found

    def only_block(self):
        blocks = self.blocks()
        need(len(blocks) == 1, f"expected one block, found {blocks}")
        return blocks[0]

    def block(self, kind):
        """The first block of this kind."""
        blocks = self.blocks()
        for block in blocks:
            if block.kind == kind:
                return block
        raise Broken(f"no {kind} block, found {blocks}")


class Block:
    def __init__(self, block_id, raw, text, depth):
        self.id = block_id
        self.kind = raw["ty"]
        self.data = json.loads(raw["data"] or "{}")
        self.text = text
        self.depth = depth

    def __repr__(self):
        return f"{self.kind}({self.text!r}, {self.data}, depth {self.depth})"
