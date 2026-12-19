"""The exact brain commands `heffy-cli mcp` and `heffy-cli doctor --json` run
(clients/windows/src/agent.rs: python -I -B -m heffy.cli ...), started as
real processes with a home folder of their own: an MCP handshake over stdio,
and the doctor's JSON when no brain is running."""

from __future__ import annotations

import asyncio
import json
import os
import socket
import subprocess
import time
import sys
import uuid

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

BRAIN = [sys.executable, "-I", "-B", "-m", "heffy.cli"]


def private_env(tmp_path):
    home = tmp_path / "home"
    local = tmp_path / "local"
    app_data = tmp_path / "appdata"
    temp = tmp_path / "temp"
    for folder in (home, local, app_data, temp):
        folder.mkdir(parents=True, exist_ok=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith("HEFFY_")}
    env.update(
        HOME=str(home),
        USERPROFILE=str(home),
        APPDATA=str(app_data),
        LOCALAPPDATA=str(local),
        XDG_DATA_HOME=str(tmp_path / "xdg-data"),
        XDG_CONFIG_HOME=str(tmp_path / "xdg-config"),
        TEMP=str(temp),
        TMP=str(temp),
        HEFFY_KEYCHAIN_SERVICE=f"dev.heffy.test-cli-{uuid.uuid4().hex}",
        PYTHONUTF8="1",
    )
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


def _windows_elevated() -> bool:
    if os.name != "nt":
        return False
    try:
        import ctypes

        return bool(ctypes.windll.shell32.IsUserAnAdmin())
    except Exception:
        return False


def run_cli(args, env, tmp_path):
    command = [*BRAIN, *args]
    if not _windows_elevated():
        return subprocess.run(
            command,
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=120,
        )
    wrapper = tmp_path / "run-at-medium.cmd"
    out_file = tmp_path / "medium-stdout.txt"
    err_file = tmp_path / "medium-stderr.txt"
    code_file = tmp_path / "medium-exit.txt"
    set_keys = {
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "TEMP",
        "TMP",
        "HEFFY_KEYCHAIN_SERVICE",
        "PYTHONUTF8",
    }
    lines = ["@echo off"]
    for key in sorted(set_keys):
        if key in env:
            lines.append(f'set "{key}={env[key]}"')
    lines.extend(
        [
            f'cd /d "{tmp_path}"',
            f'{subprocess.list2cmdline(command)} > "{out_file}" 2> "{err_file}"',
            f'echo %ERRORLEVEL%> "{code_file}"',
        ]
    )
    wrapper.write_text("\r\n".join(lines) + "\r\n", encoding="mbcs")
    subprocess.run(
        ["runas.exe", "/trustlevel:0x20000", f'cmd.exe /d /c ""{wrapper}""'],
        timeout=120,
        check=False,
    )
    deadline = time.monotonic() + 120
    while not code_file.exists() and time.monotonic() < deadline:
        time.sleep(0.25)
    code = int(code_file.read_text(encoding="ascii").strip()) if code_file.exists() else 1
    stdout = out_file.read_text(encoding="utf-8", errors="replace") if out_file.exists() else ""
    stderr = err_file.read_text(encoding="utf-8", errors="replace") if err_file.exists() else ""
    return subprocess.CompletedProcess(command, code, stdout, stderr)


def test_heffy_cli_diagnostics_export_without_a_brain(tmp_path):
    out = tmp_path / "bundle.zip"
    env = private_env(tmp_path)
    result = run_cli(["diagnostics", "export", "--out", str(out)], env, tmp_path)
    assert result.returncode == 0, result.stderr
    assert result.stdout.strip() == str(out)
    assert out.is_file()


def test_heffy_cli_doctor_json_without_a_brain(tmp_path):
    port = free_port()
    out = run_cli(["doctor", "--json", "--port", str(port)], private_env(tmp_path), tmp_path)
    assert out.returncode == 1, out.stderr
    report = json.loads(out.stdout)
    assert report["schema"] == 1 and report["ok"] is False
    assert report["checks"]["brain"]["status"] == "not_running"
    assert f"127.0.0.1:{port}" in report["checks"]["brain"]["detail"]
    assert report["fixes"][0].startswith("Start Heffy from the Start menu")
