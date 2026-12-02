# SPDX-License-Identifier: AGPL-3.0-only
"""Exercise the installed engine's framed protocol as the image's default user."""

import json
import struct
import subprocess
import sys

request = json.dumps({
    "protocol": "ruby-local-v1",
    "profile": "opencompany-code-v1",
    "execution_id": "container-smoke",
    "source": "6 * 7",
    "filename": "container-smoke.rb",
    "validate_only": False,
    "globals": {},
    "catalog": [],
    "limits": {
        "memory_bytes": 32 * 1024 * 1024,
        "instructions": 10_000_000,
        "wall_ms": 5000,
        "cpu_ms": 1000,
        "source_bytes": 256 * 1024,
        "result_bytes": 1024 * 1024,
        "calls": 50,
        "log_bytes": 64 * 1024,
    },
}).encode()

with subprocess.Popen(
    [
        "docker", "run", "--rm", "-i", "--network", "none", "--read-only",
        "--entrypoint", "/bin/sh", sys.argv[1], "-ec",
        'test "$(id -u)" -ne 0; sha256sum --status -c /usr/local/share/ruby-engine.sha256; '
        'exec env -i /usr/local/bin/ruby-engine',
    ],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
) as engine:
    # EOF means cancellation to the engine. Keep stdin open until the result.
    engine.stdin.write(struct.pack(">I", len(request)) + request)
    engine.stdin.flush()
    header = engine.stdout.read(4)
    if len(header) != 4:
        raise RuntimeError("The engine exited without a result frame")
    (size,) = struct.unpack(">I", header)
    if not 1 <= size <= 8 * 1024 * 1024:
        raise RuntimeError("Invalid engine frame length")
    reply = json.loads(engine.stdout.read(size))
    if (
        reply["kind"] != "completed"
        or reply["protocol"] != "ruby-local-v1"
        or reply["execution_id"] != "container-smoke"
        or reply.get("error") is not None
        or reply.get("result") != 42
    ):
        raise RuntimeError(f"Unexpected result from the mruby smoke: {reply}")
    engine.stdin.close()
    if engine.wait(timeout=10) != 0:
        raise RuntimeError("The engine exited unsuccessfully")
