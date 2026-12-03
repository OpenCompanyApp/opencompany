# SPDX-License-Identifier: AGPL-3.0-only
"""Rehearse the PHP production image rollback on one disposable CI database."""

from base64 import b64encode
from contextlib import contextmanager
from http.cookiejar import CookieJar
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.parse import unquote
from urllib.request import HTTPCookieProcessor, Request, build_opener
from uuid import UUID, uuid4

BASE = "http://127.0.0.1:8000"
EMAIL = "rollback@example.test"
PRESET_EVENT = "workspace.governance_preset_changed"
FIXTURE = Path(__file__).with_name("php-image-rollback-fixture.php").read_text()


class Api:
    """Establish a separate browser-style session after each runtime switch."""

    def __init__(self, password):
        self.cookies = CookieJar()
        self.client = build_opener(HTTPCookieProcessor(self.cookies))
        self.request("/api/v1/auth/csrf", status=204)
        self.request("/api/v1/auth/login", method="POST",
                     payload={"email": EMAIL, "password": password})

    def request(self, path, *, method="GET", status=200, payload=None, idempotency_key=None):
        headers = {"Accept": "application/json", "Origin": BASE, "Referer": BASE + "/"}
        if idempotency_key is not None:
            headers["Idempotency-Key"] = idempotency_key
        data = None
        if payload is not None:
            token = next(cookie.value for cookie in self.cookies if cookie.name == "XSRF-TOKEN")
            headers.update({"Content-Type": "application/json", "X-XSRF-TOKEN": unquote(token)})
            data = json.dumps(payload).encode()
        try:
            with self.client.open(Request(BASE + path, data, headers, method=method), timeout=10) as response:
                assert response.status == status, f"{method} {path}: expected HTTP {status}, got {response.status}"
                body = response.read()
                return json.loads(body) if body else None
        except HTTPError as error:
            detail = ""
            with error:
                # Only expose validation responses from these synthetic requests.
                if error.code == 422:
                    detail = ": " + error.read(8192).decode("utf-8", errors="replace")
            raise RuntimeError(f"{method} {path}: expected HTTP {status}, got {error.code}{detail}") from None

    def post(self, path, **payload):
        # Every create in this rehearsal declares Idempotency-Key in OpenAPI.
        return self.request(path, method="POST", status=201, payload=payload,
                            idempotency_key=str(uuid4()))

    def patch(self, path, **payload):
        return self.request(path, method="PATCH", payload=payload)


def wait_for_health(process, name):
    """Wait for startup, with an explicit deadline and early exit on a crashed process."""
    client = build_opener()
    end = time.monotonic() + 60
    while time.monotonic() < end and process.poll() is None:
        try:
            with client.open(BASE + "/up", timeout=2) as response:
                if response.status == 200:
                    return
        except (URLError, TimeoutError):
            pass
        time.sleep(1)
    raise RuntimeError(f"{name} did not serve /up (exit status {process.poll()})")


@contextmanager
def web_server(command, name, cwd, env):
    """Stop one runtime before starting the other on the same origin."""
    with tempfile.TemporaryFile() as logs:
        process = subprocess.Popen(command, cwd=cwd, env=env, stdout=logs, stderr=subprocess.STDOUT)
        try:
            wait_for_health(process, name)
            yield
        except Exception:
            logs.seek(0)
            sys.stderr.buffer.write(logs.read())
            raise
        finally:
            if name == "PHP":
                subprocess.run(["docker", "stop", "-t", "5", "php-rollback-ci"], check=False)
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def database(sql):
    """Read assertions directly from the service, including private event rows."""
    result = subprocess.check_output([
        "docker", "exec", "-i", os.environ["POSTGRES_CONTAINER"],
        "psql", "-XAt", "-v", "ON_ERROR_STOP=1", "-U", "postgres", "-d", "avok_rollback_ci",
    ], input=sql, text=True, timeout=30)
    return json.loads(result)


def migration_history():
    return database("SELECT json_agg(m ORDER BY id) FROM migrations m;")


def event_history(workspace_id):
    return database(f"""
        SELECT json_agg(json_build_array(id, position, type) ORDER BY position)
        FROM workspace_events WHERE workspace_id = '{workspace_id}';
    """)


def assert_appended(before, after):
    """Ensure every new event follows all prior persisted positions in this workspace."""
    assert len(after) > len(before), "Expected new workspace events"
    assert after[:len(before)] == before, "Previously committed events changed"
    positions = [position for _, position, _ in after]
    assert all(position > 0 for position in positions), "Event position was invalid"
    assert all(left < right for left, right in zip(positions, positions[1:])), "Event positions collided"


def assert_reads(api, expected):
    for path, key, value in expected:
        assert api.request(path)[key] == value, f"Value mismatch for {key} at {path}"


def rehearse(image, binary, directory):
    """Run the actual migration CLI and web runtimes without replacing the schema."""
    password = secrets.token_urlsafe(24)
    settings = {
        "APP_ENV": "production",
        "APP_DEBUG": "false",
        "APP_KEY": "base64:" + b64encode(secrets.token_bytes(32)).decode(),
        "APP_URL": BASE,
        "DB_CONNECTION": "pgsql",
        "DB_HOST": "127.0.0.1",
        "DB_PORT": "5432",
        "DB_DATABASE": "avok_rollback_ci",
        "DB_USERNAME": "postgres",
        "DB_PASSWORD": "postgres",  # disposable GitHub service credential
        "CACHE_STORE": "database",
        "SESSION_DRIVER": "database",
        "SESSION_SECURE_COOKIE": "false",
        "SANCTUM_STATEFUL_DOMAINS": "127.0.0.1:8000",
        "QUEUE_CONNECTION": "database",
        "BROADCAST_CONNECTION": "log",
        "LOG_CHANNEL": "stderr",
        "TRUSTED_HOSTS": "127.0.0.1",
        "SERVER_HOST": "127.0.0.1",
        "SERVER_PORT": "8000",
    }
    env = os.environ | settings
    print("::add-mask::" + settings["APP_KEY"], flush=True)
    print("::add-mask::" + password, flush=True)
    env_file = directory / "app.env"
    env_file.touch(mode=0o600)
    env_file.write_text("".join(f"{key}={value}\n" for key, value in settings.items()))
    docker = ["docker", "run", "--rm", "--network", "host", "--env-file", str(env_file)]
    php = docker + ["--entrypoint", "php", image]

    print("Migrating and seeding the PHP production image", flush=True)
    subprocess.run(php + ["artisan", "migrate", "--force"], check=True, timeout=120)
    seed = subprocess.check_output(
        docker + ["-i", "--env", "ROLLBACK_PASSWORD", "--entrypoint", "php", image,
                  "/dev/stdin", "seed"], input=FIXTURE, text=True,
        env=os.environ | {"ROLLBACK_PASSWORD": password}, timeout=30,
    )
    fixture = json.loads(seed)
    workspace_id = UUID(fixture["workspace"])
    workspace = f"/api/v1/workspaces/{workspace_id}"
    profile = workspace + "/settings/workspace"
    documents = workspace + "/documents"
    php_history = migration_history()

    print("Adopting the PHP schema and writing through the Avok API", flush=True)
    subprocess.run([binary, "migrate", "--force"], cwd=directory, env=env, check=True, timeout=120)
    adopted_history = migration_history()
    assert len(adopted_history) > len(php_history), "Avok did not add its migrations"
    assert adopted_history[:len(php_history)] == php_history, "Avok changed PHP migration history"
    legacy_events = event_history(workspace_id)
    assert [kind for _, _, kind in legacy_events] == ["rollback.fixture"], "Missing seeded PHP event"
    with web_server([binary, "serve"], "Avok", directory, env):
        api = Api(password)
        channel = api.post(workspace + "/channels", name="Rollback CI")["id"]
        messages = f"{workspace}/channels/{channel}/messages"
        message = api.post(messages, content="Message from Avok")["id"]
        document = api.post(documents, title="Avok document", content="Document from Avok",
                            content_format="markdown")["id"]
        table = api.post(workspace + "/tables", name="Rollback CI",
                         columns=[{"name": "Marker", "type": "text"}])["id"]
        table_path = f"{workspace}/tables/{table}"
        marker, = api.request(table_path + "/columns")["data"]
        assert marker["name"] == "Marker", "Initial table column was not created"
        column = marker["id"]
        row = api.post(table_path + "/rows", data={column: "Original value"})["id"]
        row_path = f"{table_path}/rows/{row}"
        api.patch(row_path, data={column: "Updated by Avok"})
        api.patch(profile, governance_preset="personal")
    subprocess.run([binary, "routines:tick"], cwd=directory, env=env, check=True, timeout=30)
    avok_events = event_history(workspace_id)
    assert_appended(legacy_events, avok_events)
    assert avok_events[-1][2] == PRESET_EVENT, "Avok profile change did not append an event"

    print("Starting the unmodified PHP image against the adopted database", flush=True)
    # The stock entrypoint always runs migrate. Invoke the image's production
    # FrankenPHP command directly because rollback must not run PHP migrations.
    php_web = docker + ["--name", "php-rollback-ci", "--entrypoint", "php", image,
                        "artisan", "octane:start", "--server=frankenphp", "--host=0.0.0.0",
                        "--port=8000", "--max-requests=1000", "--caddyfile=/app/docker/Caddyfile"]
    status = subprocess.check_output(php + ["artisan", "migrate:status", "--no-ansi"],
                                     text=True, timeout=30)
    print(status, flush=True)
    assert "Ran" in status and "Pending" not in status, "PHP migration status is not clean"
    expected = [
        (f"{messages}/{message}", "content", "Message from Avok"),
        (f"{documents}/{document}", "content", "Document from Avok"),
        (row_path, "data", {column: "Updated by Avok"}),
    ]
    with web_server(php_web, "PHP", directory, env):
        api = Api(password)
        assert_reads(api, expected)
        php_message = api.post(messages, content="Message from PHP")["id"]
        php_document = api.post(documents, title="PHP document", content="Document from PHP",
                                 content_format="markdown")["id"]
        api.patch(profile, governance_preset="company")

        # Use the image's database queue and a real serialized application job
        # on its own queue so unrelated jobs cannot satisfy the worker check.
        subprocess.run(["docker", "exec", "-i", "php-rollback-ci", "php", "/dev/stdin",
                        "enqueue", str(workspace_id), fixture["blank_document"]], input=FIXTURE, text=True,
                       check=True, timeout=30)
        assert database("SELECT count(*) FROM jobs WHERE queue = 'rollback-ci';") == 1, "PHP job was not queued"
        worker = subprocess.check_output(
            ["docker", "exec", "php-rollback-ci", "php", "artisan", "queue:work", "database",
             "--queue=rollback-ci", "--once", "--tries=1", "--no-ansi"], text=True, timeout=60,
        )
        print(worker, flush=True)
        assert "IndexDocumentJob" in worker and "DONE" in worker, "PHP queue job did not complete"
        assert database("SELECT count(*) FROM jobs WHERE queue = 'rollback-ci';") == 0, "PHP job remained queued"
        assert database("SELECT count(*) FROM failed_jobs;") == 0, "PHP recorded a failed job"

    assert migration_history() == adopted_history, "PHP rollback changed migration history"
    php_events = event_history(workspace_id)
    assert_appended(avok_events, php_events)
    assert php_events[-1][2] == PRESET_EVENT, "PHP profile change did not append an event"

    print("Restarting Avok to verify PHP writes and event cursor continuity", flush=True)
    with web_server([binary, "serve"], "Avok", directory, env):
        api = Api(password)
        assert_reads(api, expected + [
            (f"{messages}/{php_message}", "content", "Message from PHP"),
            (f"{documents}/{php_document}", "content", "Document from PHP"),
            (profile, "governance_preset", "company"),
        ])
        api.patch(profile, governance_preset="team")
    final_events = event_history(workspace_id)
    assert_appended(php_events, final_events)
    assert final_events[-1][2] == PRESET_EVENT, "Avok did not append after PHP rollback"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="avok-rollback-") as directory:
        rehearse(sys.argv[1], sys.argv[2], Path(directory))
