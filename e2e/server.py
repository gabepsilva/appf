"""A throwaway AppFlowy server in containers. It exists only inside `with ThrowawayServer(...)`."""

import json
import os
import re
import secrets
import socket
import subprocess
import sys
import urllib.request

FOLDER = os.path.dirname(os.path.abspath(__file__))
NEWEST_IMAGES = {
    "E2E_CLOUD_IMAGE": "appflowyinc/appflowy_cloud:latest",
    "E2E_GOTRUE_IMAGE": "appflowyinc/gotrue:latest",
    "E2E_WEB_IMAGE": "appflowyinc/appflowy_web:latest",
    "E2E_WORKER_IMAGE": "appflowyinc/appflowy_worker:latest",
    "E2E_SEARCH_IMAGE": "appflowyinc/appflowy_search:latest",
}


class ThrowawayServer:
    """Starts the containers on entry, and deletes them with their data on every way out."""

    email = "tester@example.com"

    def __init__(self, newest=False, web=False):
        self.newest = newest
        self.web = web
        self.port = free_port()
        self.url = f"http://localhost:{self.port}"
        self.password = secrets.token_hex(16)
        self.project = f"appf-e2e-{os.getpid()}"
        self.environment = {
            **os.environ,
            "E2E_PORT": str(self.port),
            "COMPOSE_PROFILES": "web" if web else "",
            "E2E_SECRET": secrets.token_hex(32),
            **(NEWEST_IMAGES if newest else {}),
        }

    def __enter__(self):
        try:
            if self.newest:
                self.compose("pull", "--quiet", "cloud", "gotrue", "worker", "appflowy_search", *(["web"] if self.web else []))
            self.compose("up", "--detach", "--wait", "--wait-timeout", "240", "--quiet-pull")
            self.create_test_user()
        except (subprocess.CalledProcessError, OSError) as error:
            self.print_logs()
            self.delete()
            sys.exit(f"The server did not start: {error}")
        except BaseException:
            self.delete()
            raise
        return self

    def __exit__(self, *_):
        self.delete()

    def create_test_user(self):
        self.sign_up(self.email, self.password)

    def sign_up(self, email, password):
        """Makes a user who can sign in, as the sign-up page of the web app does."""
        token = self.request("/gotrue/signup", {"email": email, "password": password})["access_token"]
        answer = self.request(f"/api/user/verify/{token}")
        if answer.get("code", 0) != 0:
            raise RuntimeError(f"{email} cannot sign up: {answer.get('message')}")

    def database_view(self, beside, database_view, name, layout):
        """Adds a view that `appf` has no command for to a database. Returns the id of the view."""
        account = {"email": self.email, "password": self.password}
        token = self.request("/gotrue/token?grant_type=password", account)["access_token"]
        workspace = self.request("/api/workspace", token=token)["data"][0]["workspace_id"]
        databases = self.request(f"/api/workspace/{workspace}/database", token=token)["data"]
        database = next(item["id"] for item in databases
                        if any(view["view_id"] == database_view for view in item["views"]))
        body = {"parent_view_id": beside, "database_id": database, "layout": layout, "name": name,
                "embedded": False}
        path = f"/api/workspace/{workspace}/page-view/{beside}/database-view"
        answer = self.request(path, body, token)
        if "data" not in answer:
            raise RuntimeError(f"no view was made: {answer}")
        return answer["data"]["view_id"]

    def make_space_custom(self, space_id):
        """Gives a space Custom access, as Manage Space of the web app does. `appf` has no command
        for Custom access. Returns nothing."""
        account = {"email": self.email, "password": self.password}
        token = self.request("/gotrue/token?grant_type=password", account)["access_token"]
        workspace = self.request("/api/workspace", token=token)["data"][0]["workspace_id"]
        permission = {"visibility": "custom", "owner_access_level": 50,
                      "member_default_access_level": 30, "everyone_else_access_level": 10,
                      "invite_policy": "owners_only", "sidebar_edit_policy": "owners_only",
                      "invite_link_enabled": False,
                      "security": {"disable_guests": False, "disable_public_links": False,
                                   "disable_export": False}}
        answer = self.request(f"/api/workspace/{workspace}/spaces/{space_id}",
                              {"permission": permission}, token, "PATCH")
        if answer.get("code", 0) != 0:
            raise RuntimeError(f"the space did not become custom: {answer}")

    def approve_links(self):
        """The Approve links of the access request emails the server sent, newest first, as the
        HTML of the email holds them."""
        found = []
        for message in self.mail("/api/v1/messages")["messages"]:
            if "requested access" in message["Subject"]:
                html = self.mail(f"/api/v1/message/{message['ID']}")["HTML"]
                found += re.findall(r'href="([^"]*approve-request[^"]*)"', html)
        return found

    def mail(self, path):
        """Reads the API of the mail catcher, which only the containers can reach."""
        answer = subprocess.run(
            ["docker", "compose", "--progress", "quiet", "--project-name", self.project,
             "--file", os.path.join(FOLDER, "compose.yml"), "exec", "-T", "proxy",
             "wget", "-qO-", f"http://mail:8025{path}"],
            env=self.environment, stdin=subprocess.DEVNULL, capture_output=True, check=True,
        )
        return json.loads(answer.stdout)

    def name_the_user(self, name):
        """Changes the name of the test user, as the settings of the web app do."""
        account = {"email": self.email, "password": self.password}
        token = self.request("/gotrue/token?grant_type=password", account)["access_token"]
        self.request("/api/user/update", {"name": name}, token)

    def save_version(self, page_id, name):
        """Saves a page as it is now as a named version in its Version history. Returns the id.

        The 0.22.6 server makes a version of a document only when a client asks, and the web app
        never asks. Its admin can, so the test user is made an admin for this one request.
        """
        admin = {"email": "admin@example.com", "password": self.environment["E2E_SECRET"]}
        admin_token = self.request("/gotrue/token?grant_type=password", admin)["access_token"]
        account = {"email": self.email, "password": self.password}
        user = self.request("/gotrue/token?grant_type=password", account)["user"]["id"]
        self.request(f"/gotrue/admin/users/{user}", {"role": "supabase_admin"}, admin_token, "PUT")
        try:
            token = self.request("/gotrue/token?grant_type=password", account)["access_token"]
            workspace = self.request("/api/workspace", token=token)["data"][0]["workspace_id"]
            body = {"workspace_id": workspace, "object_id": page_id, "name": name}
            answer = self.request("/api/admin/collab-document/history", body, token)
        finally:
            self.request(f"/gotrue/admin/users/{user}", {"role": "authenticated"}, admin_token, "PUT")
        if answer.get("code") != 0:
            raise RuntimeError(f"no version was saved: {answer}")
        return answer["data"]

    def request(self, path, body=None, token=None, method=None):
        request = urllib.request.Request(
            self.url + path,
            data=json.dumps(body).encode() if body else None,
            headers={"Content-Type": "application/json",
                     **({"Authorization": f"Bearer {token}"} if token else {})},
            method=method,
        )
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response)

    def print_logs(self):
        self.compose("ps", "--all", check=False)
        for service in ("gotrue", "cloud", "worker", "appflowy_search", "storage", "proxy"):
            self.compose("logs", "--no-color", "--tail", "25", service, check=False)

    def delete(self):
        self.compose("down", "--volumes", "--remove-orphans", "--timeout", "0")

    def compose(self, *arguments, check=True):
        subprocess.run(
            ["docker", "compose", "--progress", "quiet", "--project-name", self.project,
             "--file", os.path.join(FOLDER, "compose.yml"), *arguments],
            env=self.environment, stdin=subprocess.DEVNULL, stdout=sys.stderr, check=check,
        )


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]
