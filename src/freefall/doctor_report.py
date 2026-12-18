"""`doctor --json`: one JSON object a person or a coding agent can read.

The schema (version 1) is documented in skills/heffy/SKILL.md and stays
stable: fields may be added, none are renamed or removed without a new
`schema` number.

    {
      "schema": 1,
      "name": "heffy",
      "version": "0.2.0",          # this brain package
      "ok": true,                  # every check with "required": true is ok
      "checks": {
        "brain":       {...},      # the brain answers on 127.0.0.1:<port>
        "app":         {...},      # the Heffy app is connected to that brain
        "model":       {...},      # the app's model can plan (its key reached the brain)
        "speech":      {...},      # speech-to-text can run (optional)
        "permissions": {...},      # microphone and input limits (optional)
        "safety":      {...}       # confirmations and Drive, as the app set them (information)
      },
      "fixes": ["..."]             # what to do, in order, each once
    }

Every check is {"ok", "required", "status", "detail", "fix"}. `status` is a
short fixed word (listed per check below), `detail` and `fix` are plain
sentences, `fix` is null when there is nothing to do.

What the app uses (its model, its keys, its speech model) is known only to
the brain the app started, so the model, speech and safety checks ask that
brain over its owner-only control channel (op "health", read only). Keys
are never read or printed here: the brain says "present" or "missing".
"""

from __future__ import annotations

import asyncio
import json
import sys
from pathlib import Path

from . import __version__
from .config import split_spec

SCHEMA = 1
START_APP = "Start Heffy from the Start menu and leave it running, then run this check again."


def check(ok: bool, status: str, detail: str, fix: str | None = None, *, required: bool = True) -> dict:
    return {"ok": ok, "required": required, "status": status, "detail": detail, "fix": None if ok else fix}


async def _request(path: Path, payload: dict, timeout: float = 5.0) -> dict | None:
    """One control request; None when nothing answers at `path`. Reads the
    Windows endpoint file as freefall.mcp.Bridge does, without importing the
    MCP server (seconds of start-up for a check)."""
    if sys.platform == "win32":
        try:
            endpoint = json.loads(Path(path).read_text(encoding="utf-8"))
            port, token = int(endpoint["port"]), endpoint["token"]
            if not isinstance(token, str):
                return None
            async with asyncio.timeout(timeout):
                reader, writer = await asyncio.open_connection("127.0.0.1", port, limit=1 << 20)
        except (OSError, ValueError, KeyError, TypeError, TimeoutError):
            return None
        payload = {**payload, "token": token}
    else:
        try:
            async with asyncio.timeout(timeout):
                reader, writer = await asyncio.open_unix_connection(str(path), limit=1 << 20)
        except (OSError, TimeoutError):
            return None
    try:
        writer.write(json.dumps(payload).encode() + b"\n")
        await writer.drain()
        async with asyncio.timeout(timeout):
            line = await reader.readline()
        answer = json.loads(line)
        return answer if isinstance(answer, dict) else {"error": "malformed answer"}
    except (OSError, ValueError, TimeoutError):
        return {"error": "no answer"}
    finally:
        writer.close()


def ask_brain(port: int) -> dict | None:
    """The brain's answer to op "health", or None when no brain listens."""
    from .server import socket_path

    try:
        path = socket_path(port)
    except OSError as exc:  # ~/.freefall is not private (POSIX)
        return {"error": str(exc)}
    return asyncio.run(_request(path, {"op": "health"}))


def _port_open(port: int) -> bool:
    import socket

    with socket.socket() as s:
        s.settimeout(0.3)
        return s.connect_ex(("127.0.0.1", port)) == 0


def brain_and_app(answer: dict | None, port: int, port_open: bool) -> tuple[dict, dict, dict | None]:
    """(brain check, app check, the brain's health or None).

    brain status: running | not_running | not_heffy | stale
    app status:   connected | not_connected | several"""
    where = f"127.0.0.1:{port}"
    not_connected = check(False, "not_connected", "The Heffy app is not connected to a brain.", START_APP)
    if answer is None:
        if port_open:
            brain = check(
                False,
                "not_heffy",
                f"Something listens on {where}, but it is not a Heffy brain this user started.",
                f"Close the program that uses port {port}, then start Heffy from the Start menu.",
            )
        else:
            brain = check(False, "not_running", f"No brain is running on {where}.", START_APP)
        return brain, not_connected, None
    if answer.get("error") == "unauthorized":
        brain = check(
            False,
            "stale",
            f"The brain on {where} did not accept this user's control token.",
            "Quit Heffy from its tray icon and start it again from the Start menu.",
        )
        return brain, not_connected, None
    running = check(True, "running", f"The brain is running on {where}.")
    if answer.get("offline"):
        app = check(
            False,
            "not_connected",
            "A brain is running, but no app is connected to it, so nothing is shared and nothing can act.",
            START_APP,
        )
        return running, app, None
    error = answer.get("error")
    if error == "connect only one app for MCP control":
        app = check(
            False,
            "several",
            "More than one app is connected to this brain, so it cannot tell which one to report on.",
            "Close the other Heffy windows or clients and keep one app running.",
        )
        return running, app, None
    app = check(True, "connected", "The Heffy app is connected to the brain.")
    value = answer.get("value")
    if error is not None or not isinstance(value, dict):
        # An older brain without op "health": running and connected, the rest unknown.
        return running, app, None
    return running, app, value


def model_check(health: dict | None, cfg, local_up=None, plan=None) -> dict:
    """status: ready | key_missing | server_down | not_signed_in | unknown"""
    if health is None:
        return check(False, "unknown", "The model is unknown until the app is connected.", START_APP)
    spec = str(health.get("provider") or "")
    vendor, _ = split_spec(spec)
    if vendor in ("", "none", "off"):
        return check(
            False,
            "not_set",
            "No model is chosen, so Heffy cannot plan anything.",
            "Open Heffy, go to Settings > Models and connect a model.",
        )
    if health.get("provider_key") == "missing":
        return check(
            False,
            "key_missing",
            f"Heffy uses {spec}, but its key is not saved, so every request fails.",
            "Open Heffy, go to Settings > API keys and paste the key, or pick another model in Settings > Models.",
        )
    from .cli import LOCAL_SERVERS

    if vendor in LOCAL_SERVERS:
        up = local_up(cfg) if local_up else _local_up_now(cfg)
        if vendor not in up:
            name, start = LOCAL_SERVERS[vendor]
            return check(
                False,
                "server_down",
                f"Heffy uses {spec}, which runs on {name}, and {name} is not serving any model.",
                f"Start {name} ({start}) and load a model.",
            )
    if vendor in ("chatgpt", "codex"):
        signed_in = plan(cfg) if plan else _chatgpt_signed_in(cfg)
        if not signed_in:
            return check(
                False,
                "not_signed_in",
                f"Heffy uses your ChatGPT plan ({spec}), but the Codex CLI is not signed in with ChatGPT.",
                "Run codex login in a terminal, then try again.",
            )
    return check(True, "ready", f"Heffy plans with {spec}.")


def _local_up_now(cfg) -> set[str]:
    from .cli import _local_servers, _local_up

    return _local_up(asyncio.run(_local_servers(cfg)))


def _chatgpt_signed_in(cfg) -> bool:
    from .cli import chatgpt_plan_check

    line, _ = chatgpt_plan_check(cfg)
    return "signed in with ChatGPT" in line


def speech_check(health: dict | None) -> dict:
    """status: ready | off | not_ready | unknown (never required: typing works)"""
    if health is None or not isinstance(health.get("speech"), dict):
        return check(False, "unknown", "Speech is unknown until the app is connected.", START_APP, required=False)
    s = health["speech"]
    spec = s.get("stt")
    if s.get("where") == "off":
        return check(
            False,
            "off",
            "Voice is off. Typing works.",
            "To talk to Heffy, pick a speech model in Settings > Voice.",
            required=False,
        )
    if s.get("ready"):
        where = {
            "device": "on this computer, so your voice never leaves it",
            "hosted": "by a speech service, so your voice is sent there",
            "scripted": "by a test script",
        }.get(s.get("where"), "")
        return check(True, "ready", f"Voice uses {spec}. Speech is turned into text {where}.", required=False)
    return check(
        False,
        "not_ready",
        f"Voice is set to {spec}, but it cannot run yet.",
        s.get("problem") or "Open Settings > Voice and pick a speech model again.",
        required=False,
    )


def _windows_microphone() -> str:
    """"allowed", "blocked" or "unknown": the Windows privacy switches for
    the microphone (the whole device, this user, and desktop apps)."""
    try:
        import winreg
    except ImportError:
        return "unknown"
    base = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone"
    places = [
        (winreg.HKEY_LOCAL_MACHINE, base),
        (winreg.HKEY_CURRENT_USER, base),
        (winreg.HKEY_CURRENT_USER, base + r"\NonPackaged"),
    ]
    seen = False
    for root, key in places:
        try:
            with winreg.OpenKey(root, key) as k:
                value, _ = winreg.QueryValueEx(k, "Value")
        except OSError:
            continue
        seen = True
        if str(value).lower() == "deny":
            return "blocked"
    return "allowed" if seen else "unknown"


def _elevated() -> bool:
    try:
        import ctypes

        return bool(ctypes.windll.shell32.IsUserAnAdmin())
    except Exception:
        return False


def permissions_check(microphone=None, elevated=None) -> dict:
    """status: ok | microphone_blocked | needs_permissions (macOS)"""
    if sys.platform == "win32":
        mic = (microphone or _windows_microphone)()
        admin = (elevated or _elevated)()
        limit = (
            ""
            if admin
            else " Heffy cannot click or type into windows that run as administrator; Windows keeps them apart."
        )
        if mic == "blocked":
            return check(
                False,
                "microphone_blocked",
                "Windows blocks the microphone for desktop apps, so Heffy cannot hear you." + limit,
                "Open Windows Settings > Privacy & security > Microphone and turn on Microphone access "
                "and Let desktop apps access your microphone.",
                required=False,
            )
        return check(
            True, "ok", "Screen capture needs no permission on Windows. The microphone is not blocked." + limit, required=False
        )
    from .cli import _perm_checks

    missing = [name for name, status, _ in _perm_checks() if status != "ok" and name != "Microphone"]
    if missing:
        return check(
            False,
            "needs_permissions",
            "Not granted yet: " + ", ".join(missing) + ".",
            "Run the doctor without --json to see how to grant them.",
            required=False,
        )
    return check(True, "ok", "Every permission Heffy needs is granted.", required=False)


def safety_check(health: dict | None) -> dict:
    """status: confirmations_on | confirmations_off | unknown. Information
    only: an agent cannot change these, only the person in the app can."""
    if health is None:
        return check(False, "unknown", "The safety settings are unknown until the app is connected.", required=False)
    on = bool(health.get("confirmations"))
    drive = "allowed" if health.get("drive_consent") else "not allowed"
    words = "Heffy asks you" if on else "Confirmations are off in the app, so Heffy does not ask"
    return check(
        True,
        "confirmations_on" if on else "confirmations_off",
        f"{words} before it sends, deletes, pays or enters a password. Drive mode (moving your mouse) is {drive}.",
        required=False,
    )


def report(cfg, port: int = 8765, *, ask=None, port_open=None, local_up=None, plan=None, microphone=None, elevated=None) -> dict:
    answer = (ask or ask_brain)(port)
    is_open = (port_open or _port_open)(port) if answer is None else True
    brain, app, health = brain_and_app(answer, port, is_open)
    checks = {
        "brain": brain,
        "app": app,
        "model": model_check(health, cfg, local_up, plan),
        "speech": speech_check(health),
        "permissions": permissions_check(microphone, elevated),
        "safety": safety_check(health),
    }
    if health and health.get("version") and health["version"] != __version__:
        brain["detail"] += f" It is version {health['version']}."
    fixes: list[str] = []
    for c in checks.values():
        if c["fix"] and c["fix"] not in fixes:
            fixes.append(c["fix"])
    return {
        "schema": SCHEMA,
        "name": "heffy",
        "version": __version__,
        "ok": all(c["ok"] for c in checks.values() if c["required"]),
        "checks": checks,
        "fixes": fixes,
    }
