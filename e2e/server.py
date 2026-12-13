"""A throwaway AppFlowy server in containers. It exists only inside `with ThrowawayServer(...)`."""

import json
import os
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
                self.compose("pull", "--quiet", "cloud", "gotrue", *(["web"] if self.web else []))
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
        account = {"email": self.email, "password": self.password}
        token = self.request("/gotrue/signup", account)["access_token"]
        self.request(f"/api/user/verify/{token}")

    def request(self, path, body=None):
        request = urllib.request.Request(
            self.url + path,
            data=json.dumps(body).encode() if body else None,
            headers={"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response)

    def print_logs(self):
        self.compose("ps", "--all", check=False)
        for service in ("gotrue", "cloud", "storage", "proxy"):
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
