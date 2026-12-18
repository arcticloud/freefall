"""The exact brain commands `heffy-cli mcp` and `heffy-cli doctor --json` run
(clients/windows/src/agent.rs: python -I -B -m freefall.cli ...), started as
real processes with a home folder of their own: an MCP handshake over stdio,
and the doctor's JSON when no brain is running."""

from __future__ import annotations

import asyncio
import json
import os
import socket
import subprocess
import sys

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

BRAIN = [sys.executable, "-I", "-B", "-m", "freefall.cli"]


def private_env(home):
    env = {k: v for k, v in os.environ.items() if not k.startswith("FREEFALL_")}
    env.update(HOME=str(home), USERPROFILE=str(home), PYTHONUTF8="1")
    return env


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def test_heffy_cli_mcp_speaks_mcp_over_stdio(tmp_path):
    async def run():
        params = StdioServerParameters(
            command=BRAIN[0], args=[*BRAIN[1:], "mcp", "--require-app"], env=private_env(tmp_path)
        )
        async with stdio_client(params) as (read, write), ClientSession(read, write) as c:
            init = await asyncio.wait_for(c.initialize(), 60)
            assert init.serverInfo.name == "heffy"
            names = {t.name for t in (await c.list_tools()).tools}
            # No app running in this home folder: nothing is captured, the tool says why.
            observed = await c.call_tool("heffy_observe", {})
            assert observed.isError and "Heffy is not running" in observed.content[0].text
        assert names == {
            "heffy_observe",
            "heffy_run_task",
            "heffy_task_status",
            "heffy_tasks",
            "heffy_act",
            "heffy_point",
            "heffy_decide",
            "heffy_stop",
            "heffy_set_mode",
        }

    asyncio.run(run())


def test_heffy_cli_doctor_json_without_a_brain(tmp_path):
    port = free_port()
    out = subprocess.run(
        [*BRAIN, "doctor", "--json", "--port", str(port)],
        env=private_env(tmp_path),
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=120,
    )
    assert out.returncode == 1, out.stderr
    report = json.loads(out.stdout)
    assert report["schema"] == 1 and report["ok"] is False
    assert report["checks"]["brain"]["status"] == "not_running"
    assert f"127.0.0.1:{port}" in report["checks"]["brain"]["detail"]
    assert report["fixes"][0].startswith("Start Heffy from the Start menu")
