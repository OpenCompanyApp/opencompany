# SPDX-License-Identifier: AGPL-3.0-only
"""Check the real SPA and API against a fresh Compose installation in CI."""

from http.cookiejar import CookieJar
import json
import re
import secrets
import subprocess
import sys
from urllib.parse import unquote
from urllib.request import Request, build_opener, HTTPCookieProcessor

base = sys.argv[1]
cookies = CookieJar()
client = build_opener(HTTPCookieProcessor(cookies))


def request(path, status=200, payload=None):
    """Reuse and update the browser-style session and CSRF cookies."""
    headers = {"Accept": "application/json" if path.startswith("/api/") else "text/html"}
    body = None
    if payload is not None:
        token = next(cookie.value for cookie in cookies if cookie.name == "XSRF-TOKEN")
        headers.update({"Content-Type": "application/json", "X-XSRF-TOKEN": unquote(token)})
        body = json.dumps(payload).encode()
    with client.open(Request(base + path, data=body, headers=headers), timeout=10) as response:
        if response.status != status:
            raise RuntimeError(f"{path} returned {response.status}, expected {status}")
        return response.read()


request("/up")
document = request("/")
assert request("/index.html") == document
assert request("/w/initial-workspace/chat") == document
assert request("/telegram/mini-app") == request("/telegram.html")
entry = re.search(rb'<script[^>]+src="(/assets/[^"]+\.js)"', document)
assert entry is not None and request(entry[1].decode()), "SPA entry asset did not load"

password = secrets.token_urlsafe(24)
credentials = {"email": "owner@example.test", "password": password}
assert json.loads(request("/api/v1/setup"))["required"] is True
request("/api/v1/auth/csrf", 204)
setup = json.loads(request("/api/v1/setup", 201, {
    **credentials, "name": "Image Smoke Owner", "password_confirmation": password,
    "workspace_name": "Initial Workspace",
}))
assert setup["workspace"]["slug"] == "initial-workspace"
assert json.loads(request("/api/v1/setup"))["required"] is False

# The default log mailer redacts verification links. Fixture only the verified
# timestamp in this disposable database so the protected create route can run.
result = subprocess.check_output([
    "docker", "compose", "exec", "-T", "postgres",
    "sh", "-ec",
    'exec psql -v ON_ERROR_STOP=1 -U "$POSTGRES_USER" -d "$POSTGRES_DB" -c "$1"',
    "sh", "UPDATE users SET email_verified_at = CURRENT_TIMESTAMP WHERE email = 'owner@example.test'",
], text=True)
assert result.strip() == "UPDATE 1"

# Discard the setup session so login must establish a new persisted session.
cookies.clear()
request("/api/v1/auth/csrf", 204)
login = json.loads(request("/api/v1/auth/login", 200, credentials))
assert login["user"]["id"] == setup["me"]["user"]["id"]
workspace = json.loads(request("/api/v1/workspaces", 201, {"name": "Image Smoke Workspace"}))
assert workspace["slug"] == "image-smoke-workspace"
