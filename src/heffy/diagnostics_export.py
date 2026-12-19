"""Local-first diagnostics bundle: one zip with facts, redacted settings,
the doctor report, recent redacted logs and the last update result.

Nothing leaves this computer until the person chooses to share the zip.
"""

from __future__ import annotations

import copy
import errno
import json
import os
import platform
import re
import stat
import sys
import tempfile
import zipfile
from collections import deque
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit

from . import __version__
from .brand import NAME
from .redact import redact

MAX_TOTAL_BYTES = 20 * 1024 * 1024
LOG_LINE_LIMIT = 2000
_ZIP_HEADROOM = 64 * 1024
_MASK = "[redacted]"
_MAX_SNAPSHOT_BYTES = 256 * 1024
_FILE_ATTRIBUTE_REPARSE_POINT = 0x400
_PRIVATE_NAMES = frozenset(
    {
        "history.json",
        "history.json.bad",
        "memory.json",
        "memory.json.bad",
        "app-notes.json",
        "app-notes.json.bad",
        "tasks.sqlite",
        "tasks.sqlite-journal",
        "tasks.sqlite-wal",
        "tasks.sqlite-shm",
        "settings.json",
        "settings.json.bad",
        "routines.json",
        "routines.json.bad",
    }
)

_SENSITIVE_PARTS = frozenset(
    {
        "key",
        "keys",
        "token",
        "secret",
        "secrets",
        "password",
        "passwords",
        "passwd",
        "pwd",
        "passcode",
        "card",
        "credential",
        "credentials",
        "authorization",
        "auth",
    }
)
_SENSITIVE_JOINED = frozenset(
    {
        "apikey",
        "accesskey",
        "secretkey",
        "privatekey",
        "cardnumber",
        "creditcard",
        "accesstoken",
        "refreshtoken",
        "idtoken",
        "password",
        "passwd",
        "pwd",
        "passcode",
        "secret",
        "credentials",
        "credential",
        "authorization",
    }
)

_DESKTOP_STRING_FIELDS = (
    "provider",
    "decider",
    "brain_url",
    "mode",
    "capture_mode",
    "live_provider",
    "voice_engine",
    "voice_language",
    "stt",
    "stt_base_url",
    "provider_base_url",
    "wake_word",
    "wake_sensitivity",
    "companion",
    "text_size",
    "font",
)
_DESKTOP_OPTIONAL_STRING_FIELDS = ("speech_model", "voice_name", "private_app", "microphone_id")
_DESKTOP_BOOL_FIELDS = (
    "auto_start_brain",
    "drive_consent",
    "confirm_risky",
    "show_buddy",
    "see_heffy",
    "follow_cursor",
    "drawing_on",
    "memory_enabled",
    "voice_on",
    "voice_local",
    "update_daily_check",
    "disclosure_accepted",
    "onboarded",
    "launch_at_login",
    "wake_on",
    "wake_chime",
    "start_mode_chosen",
    "background_hint_dismissed",
)
_DESKTOP_OPTIONAL_BOOL_FIELDS = ("update_auto",)
_DESKTOP_NUMBER_FIELDS = ("countdown", "voice_rate")
_DESKTOP_DEFAULTS: dict[str, Any] = {
    "provider": "openrouter:google/gemini-3.1-flash-lite",
    "decider": "local",
    "brain_url": "ws://127.0.0.1:8765/v1/session",
    "auto_start_brain": True,
    "mode": "dry-run",
    "capture_mode": "full",
    "private_app": None,
    "drive_consent": False,
    "confirm_risky": True,
    "countdown": 12.0,
    "show_buddy": True,
    "text_size": "default",
    "font": "system",
    "follow_cursor": True,
    "drawing_on": True,
    "see_heffy": False,
    "live_provider": "gemini-live:gemini-4-live",
    "voice_on": False,
    "voice_engine": "system",
    "voice_name": None,
    "voice_rate": 1.0,
    "voice_local": False,
    "voice_language": "auto",
    "speech_model": None,
    "stt": "openai:gpt-4o-mini-transcribe",
    "stt_base_url": "",
    "memory_enabled": True,
    "update_daily_check": False,
    "update_auto": None,
    "disclosure_accepted": False,
    "onboarded": False,
    "launch_at_login": False,
    "wake_on": False,
    "provider_base_url": "",
    "custom_providers": [],
    "start_mode_chosen": False,
    "background_hint_dismissed": False,
}
_PASSWORD_FIELD = re.compile(r'(?i)\b(?:password|passwd|pwd|passcode)"?\s*[:=]\s*')


def local_data_dir() -> Path:
    """The app's local data folder (logs, update result), per platform."""
    override = os.environ.get("HEFFY_LOCAL_DATA_DIR")
    if override:
        return Path(override).expanduser()
    local_app_data = os.environ.get("LOCALAPPDATA")
    if local_app_data:
        return Path(local_app_data).expanduser() / NAME
    if sys.platform == "win32":
        return Path.home() / "AppData" / "Local" / NAME
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / NAME
    xdg = os.environ.get("XDG_DATA_HOME")
    base = Path(xdg).expanduser() if xdg else Path.home() / ".local" / "share"
    return base / NAME


def app_data_dir() -> Path:
    """The desktop app's roaming settings folder (`%APPDATA%/Heffy`)."""
    override = os.environ.get("HEFFY_APP_DATA_DIR")
    if override:
        return Path(override).expanduser()
    app_data = os.environ.get("APPDATA")
    if app_data:
        return Path(app_data).expanduser() / NAME
    if sys.platform == "win32":
        return Path.home() / "AppData" / "Roaming" / NAME
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / NAME
    xdg = os.environ.get("XDG_CONFIG_HOME")
    base = Path(xdg).expanduser() if xdg else Path.home() / ".config"
    return base / NAME


def _install_mode() -> str:
    mode = os.environ.get("HEFFY_INSTALL_MODE")
    if mode:
        return mode
    try:
        from .local_vision import installed_brain

        if installed_brain():
            return "installed"
    except Exception:
        pass
    if getattr(sys, "frozen", False):
        return "installed"
    if os.environ.get("HEFFY_OWNER_TOKEN"):
        return "app"
    return "source"


def _is_sensitive_field(name: str) -> bool:
    text = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", str(name))
    parts = [p for p in re.split(r"[^A-Za-z0-9]+", text.lower()) if p]
    if any(p in _SENSITIVE_PARTS for p in parts):
        return True
    return "".join(parts) in _SENSITIVE_JOINED


def _redact_scalar(value: Any) -> Any:
    if isinstance(value, str):
        return redact(value)
    if isinstance(value, bool) or value is None:
        return value
    if isinstance(value, (int, float)):
        text = str(value)
        scrubbed = redact(text)
        return scrubbed if scrubbed != text else value
    return redact(str(value))


def _redact_structure(value: Any, field: str | None = None) -> Any:
    if field is not None and _is_sensitive_field(field) and value not in (None, "", [], {}):
        return _MASK
    if isinstance(value, dict):
        out: dict[str, Any] = {}
        for key, item in value.items():
            key_text = redact(str(key))
            out[key_text] = _redact_structure(item, str(key))
        return out
    if isinstance(value, (list, tuple)):
        return [_redact_structure(item) for item in value]
    return _redact_scalar(value)


def redact_settings(settings: dict[str, Any]) -> dict[str, Any]:
    """A settings dict with key/token/password/card fields masked and text scrubbed."""
    redacted = _redact_structure(settings)
    return redacted if isinstance(redacted, dict) else {}


def _encode_json(value: Any, *, pretty: bool = True) -> bytes:
    if pretty:
        return (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def _json_bytes(value: Any) -> bytes:
    return _encode_json(_redact_structure(value))


def _fit_json(value: Any, max_bytes: int) -> bytes:
    """Valid JSON bytes for `value`, replaced by a compact valid stub if too big."""
    redacted = _redact_structure(value)
    data = _encode_json(redacted)
    if len(data) <= max_bytes:
        return data
    stub: dict[str, Any] = {"truncated": True, "original_bytes": len(data)}
    if isinstance(redacted, dict):
        for key, item in redacted.items():
            if key in stub or not isinstance(item, (str, int, float, bool, type(None))):
                continue
            candidate = {**stub, str(key): item}
            if len(_encode_json(candidate, pretty=False)) <= max_bytes:
                stub = candidate
    out = _encode_json(stub, pretty=False)
    if len(out) <= max_bytes:
        return out
    minimal = _encode_json({"truncated": True}, pretty=False)
    if len(minimal) <= max_bytes:
        return minimal
    empty = b"{}"
    return empty if len(empty) <= max_bytes else b""


def _facts(extra_facts: dict[str, Any] | None) -> dict[str, Any]:
    facts: dict[str, Any] = {
        "app_version": __version__,
        "os": platform.system(),
        "os_version": platform.release(),
        "arch": platform.machine(),
        "install_mode": _install_mode(),
        "python_version": platform.python_version(),
    }
    if extra_facts:
        for key, value in extra_facts.items():
            facts[str(key)] = value
    return facts


def _sockets_available() -> bool:
    import socket

    try:
        with socket.socket():
            return True
    except Exception:
        return False


def _absolute(path: str | Path) -> Path:
    return Path(os.path.abspath(os.path.expanduser(str(path))))


def _is_reparse(info: os.stat_result) -> bool:
    if stat.S_ISLNK(info.st_mode):
        return True
    return bool(getattr(info, "st_file_attributes", 0) & _FILE_ATTRIBUTE_REPARSE_POINT)


def _trusted_root(root: Path) -> Path | None:
    try:
        info = root.lstat()
    except OSError:
        return None
    if not stat.S_ISDIR(info.st_mode) or _is_reparse(info):
        return None
    return root


def _same_file(left: os.stat_result, right: os.stat_result) -> bool:
    return (left.st_dev, left.st_ino) == (right.st_dev, right.st_ino)


def _within(path: Path, root: Path) -> bool:
    try:
        p = os.path.normcase(str(path))
        r = os.path.normcase(str(root))
        return os.path.commonpath([p, r]) == r
    except ValueError:
        return False


def _parent_folders_safe(root: Path, path: Path) -> bool:
    try:
        parts = path.relative_to(root).parts
    except ValueError:
        return False
    if not parts:
        return False
    current = root
    for part in parts[:-1]:
        current = current / part
        try:
            info = current.lstat()
        except OSError:
            return False
        if not stat.S_ISDIR(info.st_mode) or _is_reparse(info):
            return False
    return True


def _open_input(path: Path, roots: list[Path]) -> tuple[Any, os.stat_result] | None:
    """Open `path` once as a regular, single-link file under a real root.

    Rejects redirected roots/folders (symlinks or Windows junctions), directory
    links, reparse-point files and multiply linked files. Containment is checked
    against the non-resolved root and the opened handle is the one callers read.
    """
    expected = _absolute(path)
    for raw_root in roots:
        root = _trusted_root(_absolute(raw_root))
        if root is None or not expected.is_relative_to(root):
            continue
        if not _parent_folders_safe(root, expected):
            continue
        try:
            before = expected.lstat()
        except OSError:
            continue
        if not stat.S_ISREG(before.st_mode) or _is_reparse(before):
            continue
        if getattr(before, "st_nlink", 1) > 1:
            continue
        flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
        flags |= getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0)
        try:
            fd = os.open(expected, flags)
        except OSError:
            continue
        try:
            opened = os.fstat(fd)
            if not stat.S_ISREG(opened.st_mode) or getattr(opened, "st_nlink", 1) > 1 or not _same_file(before, opened):
                os.close(fd)
                continue
            try:
                after = expected.lstat()
            except OSError:
                os.close(fd)
                continue
            if _is_reparse(after) or not _same_file(opened, after):
                os.close(fd)
                continue
            real_root = Path(os.path.realpath(root))
            real_path = Path(os.path.realpath(expected))
            if not _within(real_path, real_root):
                os.close(fd)
                continue
            if real_path.name.casefold() != expected.name.casefold():
                os.close(fd)
                continue
            return os.fdopen(fd, "rb"), opened
        except Exception:
            try:
                os.close(fd)
            except OSError:
                pass
            raise
    return None


def _read_small(path: Path, roots: list[Path], limit: int) -> bytes | None:
    opened = _open_input(path, roots)
    if opened is None:
        return None
    handle, info = opened
    try:
        if info.st_size > limit:
            return None
        return handle.read(limit + 1)
    except OSError:
        return None
    finally:
        handle.close()


def _vetted_desktop_snapshot(raw: Any) -> dict[str, Any] | None:
    if not isinstance(raw, dict):
        return None
    out: dict[str, Any] = {
        "settings_source": "desktop_app",
        "note": "Vetted, redacted snapshot of the desktop app's effective settings (with app defaults).",
    }
    for key, default in _DESKTOP_DEFAULTS.items():
        if key == "custom_providers":
            continue
        out[key] = default
    for key in _DESKTOP_STRING_FIELDS:
        value = raw.get(key)
        if isinstance(value, str) and len(value) <= 2048:
            out[key] = value
    for key in _DESKTOP_OPTIONAL_STRING_FIELDS:
        value = raw.get(key)
        if isinstance(value, str) and len(value) <= 2048:
            out[key] = value
        elif value is None and key in raw:
            out[key] = None
    for key in _DESKTOP_BOOL_FIELDS:
        value = raw.get(key)
        if isinstance(value, bool):
            out[key] = value
    for key in _DESKTOP_OPTIONAL_BOOL_FIELDS:
        value = raw.get(key)
        if isinstance(value, bool):
            out[key] = value
        elif value is None and key in raw:
            out[key] = None
    for key in _DESKTOP_NUMBER_FIELDS:
        value = raw.get(key)
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            number = float(value)
            if -1_000_000 < number < 1_000_000:
                out[key] = value
    providers = raw.get("custom_providers")
    if isinstance(providers, list):
        vetted: list[dict[str, str]] = []
        for item in providers[:20]:
            if not isinstance(item, dict):
                continue
            entry: dict[str, str] = {}
            for field in ("name", "base_url", "model"):
                value = item.get(field)
                if isinstance(value, str) and len(value) <= 2048:
                    entry[field] = value
            if entry:
                vetted.append(entry)
        out["custom_providers"] = vetted
    if isinstance(out.get("voice_local"), bool):
        if out["voice_local"]:
            out["effective_stt"] = out.get("speech_model") or "parakeet:v3"
        else:
            out["effective_stt"] = out.get("stt") or ""
    return redact_settings(out)


def _desktop_snapshot() -> dict[str, Any] | None:
    folder = _absolute(app_data_dir())
    raw = _read_small(folder / "settings.json", [folder], _MAX_SNAPSHOT_BYTES)
    if raw is None:
        return None
    try:
        value = json.loads(raw.decode("utf-8-sig"))
    except (UnicodeError, ValueError):
        return {"settings_source": "desktop_app", "note": "Desktop settings.json could not be parsed."}
    return _vetted_desktop_snapshot(value)


def _standalone_settings(cfg) -> dict[str, Any]:
    out = redact_settings(cfg.public_dict())
    out["settings_source"] = "standalone_python"
    out["note"] = "Standalone Python configuration, not the desktop app's effective settings."
    return out


def _effective_config(cfg, snapshot: dict[str, Any] | None):
    if not snapshot or snapshot.get("settings_source") != "desktop_app":
        return cfg
    effective = copy.copy(cfg)
    for field in ("provider", "decider", "stt", "live_provider", "stt_base_url", "stt_language"):
        value = snapshot.get(field)
        if isinstance(value, str) and value:
            setattr(effective, field, value)
    if snapshot.get("voice_local") and isinstance(snapshot.get("speech_model"), str) and snapshot["speech_model"]:
        effective.stt = snapshot["speech_model"]
    base_url = snapshot.get("provider_base_url")
    if isinstance(base_url, str) and base_url:
        urls = dict(getattr(effective, "base_urls", {}) or {})
        urls["openai-compatible"] = base_url
        effective.base_urls = urls
    return effective


def _port_from_url(url: Any) -> int | None:
    if not isinstance(url, str) or not url.strip():
        return None
    try:
        parts = urlsplit(url.strip())
        port = parts.port
    except ValueError:
        return None
    if port is not None and 1 <= port <= 65535:
        return port
    return None


def _control_endpoint_port() -> int | None:
    try:
        from .home import home_dir
    except Exception:
        return None
    home = _absolute(home_dir())
    if not home.is_dir():
        return None
    try:
        files = list(home.glob("control-*.json"))
    except OSError:
        return None
    found: list[tuple[float, Path]] = []
    for path in files:
        try:
            found.append((path.lstat().st_mtime, path))
        except OSError:
            continue
    for _, path in sorted(found, reverse=True):
        raw = _read_small(path, [home], 4096)
        if raw is None:
            continue
        try:
            endpoint = json.loads(raw.decode("utf-8"))
        except (UnicodeError, ValueError):
            continue
        if isinstance(endpoint, dict):
            port = endpoint.get("port")
            token = endpoint.get("token")
            if isinstance(port, int) and not isinstance(port, bool) and 1 <= port <= 65535 and isinstance(token, str):
                return port
    return None


_LOG_PORT = re.compile(r"--- the brain listens on port (\d+)")


def _port_from_logs(logs_text: dict[str, str]) -> int | None:
    for kind in ("brain", "app", "update"):
        matches = _LOG_PORT.findall(logs_text.get(kind, ""))
        if matches:
            try:
                port = int(matches[-1])
            except ValueError:
                continue
            if 1 <= port <= 65535:
                return port
    return None


def _doctor_port(snapshot: dict[str, Any] | None, logs_text: dict[str, str] | None = None) -> int:
    endpoint_port = _control_endpoint_port()
    if endpoint_port is not None:
        return endpoint_port
    log_port = _port_from_logs(logs_text or {})
    if log_port is not None:
        return log_port
    if snapshot:
        port = _port_from_url(snapshot.get("brain_url"))
        if port is not None:
            return port
    raw = os.environ.get("HEFFY_PORT", "")
    try:
        port = int(raw)
        if 1 <= port <= 65535:
            return port
    except ValueError:
        pass
    return 8765


def _offline_chatgpt_model(result: dict[str, Any], captured: dict[str, Any]) -> None:
    answer = captured.get("answer")
    value = answer.get("value") if isinstance(answer, dict) else None
    provider = value.get("provider") if isinstance(value, dict) else None
    if not isinstance(provider, str):
        return
    vendor = provider.split(":", 1)[0].strip().lower()
    if vendor not in ("chatgpt", "codex"):
        return
    checks = result.get("checks")
    model = checks.get("model") if isinstance(checks, dict) else None
    if not isinstance(model, dict) or model.get("status") not in ("ready", "not_signed_in"):
        return
    from . import doctor_report

    checks["model"] = doctor_report.check(
        False,
        "unknown",
        f"Heffy uses {provider}, but its ChatGPT sign-in state is unknown here. Diagnostics export does not launch Codex.",
        "Run heffy-cli doctor to check the ChatGPT sign-in live.",
        required=True,
    )
    result["ok"] = all(c.get("ok") for c in checks.values() if isinstance(c, dict) and c.get("required"))
    fixes: list[str] = []
    for check in checks.values():
        if isinstance(check, dict) and check.get("fix") and check["fix"] not in fixes:
            fixes.append(check["fix"])
    result["fixes"] = fixes


def _doctor_text(cfg, max_bytes: int | None = None, *, port: int | None = None) -> bytes:
    from . import doctor_report

    port = 8765 if port is None else port
    captured: dict[str, Any] = {}

    def ask(brain_port: int):
        answer = doctor_report.ask_brain(brain_port)
        captured["answer"] = answer
        return answer

    def check_without_refresh(_port: int) -> dict[str, Any]:
        """Report the model check the brain already sent; never ask it to call a provider."""
        answer = captured.get("answer")
        value = answer.get("value") if isinstance(answer, dict) else None
        current = value.get("model_check") if isinstance(value, dict) else None
        return {"value": current} if isinstance(current, dict) else {"value": None}

    def offline_plan(_cfg) -> bool:
        """Skip `codex login status`: the live check is not needed for a snapshot."""
        return True

    offline = {"ask": lambda _port: None, "port_open": lambda _port: False}
    try:
        if _sockets_available():
            result = doctor_report.report(cfg, port, ask=ask, check=check_without_refresh, plan=offline_plan)
        else:
            result = doctor_report.report(cfg, port, check=check_without_refresh, plan=offline_plan, **offline)
    except Exception:
        try:
            # No live brain or network: still produce the offline checks.
            result = doctor_report.report(cfg, port, check=check_without_refresh, plan=offline_plan, **offline)
        except Exception as exc:
            result = {
                "schema": 1,
                "name": NAME.lower(),
                "version": __version__,
                "ok": False,
                "checks": {},
                "fixes": [f"The doctor report could not run ({type(exc).__name__})."],
            }
    if isinstance(result, dict):
        _offline_chatgpt_model(result, captured)
    return _fit_json(result, max_bytes) if max_bytes is not None else _json_bytes(result)


def _log_candidates(roots: list[Path]) -> dict[str, list[Path]]:
    candidates: dict[str, list[Path]] = {"app": [], "brain": [], "update": []}
    for root in roots:
        candidates["app"].extend([root / "logs" / "app.1.log", root / "logs" / "app.log"])
        candidates["brain"].extend([root / "logs" / "brain.1.log", root / "logs" / "brain.log"])
        candidates["update"].extend(
            [
                root / "updates" / "update.1.log",
                root / "updates" / "update.log",
                root / "logs" / "update.1.log",
                root / "logs" / "update.log",
                root / "update.log",
            ]
        )
    return candidates


def _tail_lines(handle, size: int, limit: int = LOG_LINE_LIMIT) -> list[str]:
    # Read a bounded tail of the file: earlier bytes cannot fit the 20 MB cap anyway.
    read_cap = max(MAX_TOTAL_BYTES * 2 + 64 * 1024, 64 * 1024)
    start = max(0, size - read_cap)
    handle.seek(start)
    raw = handle.read(read_cap + 1)
    text = raw.decode("utf-8", errors="replace")
    if start:
        newline = text.find("\n")
        if newline >= 0:
            text = text[newline + 1 :]
    lines: deque[str] = deque(maxlen=limit)
    for line in text.splitlines():
        lines.append(line)
    return list(lines)


def _ambiguous_password_record(line: str) -> bool:
    """A record with an unclosed/escaped-out password quote is dropped rather than risk a fragment."""
    for match in _PASSWORD_FIELD.finditer(line):
        index = match.end()
        if index >= len(line) or line[index] not in "\"'":
            continue
        quote = line[index]
        pos = index + 1
        closed = False
        while pos < len(line):
            char = line[pos]
            if char == "\\":
                if pos + 1 >= len(line):
                    return True
                pos += 2
                continue
            if char == quote:
                closed = True
                break
            pos += 1
        if not closed:
            return True
    return False


def _logs_text(roots: list[Path]) -> dict[str, str]:
    out: dict[str, str] = {}
    for kind, paths in _log_candidates(roots).items():
        seen: set[tuple[int, int]] = set()
        lines: list[str] = []
        for path in paths:
            opened = _open_input(path, roots)
            if opened is None:
                continue
            handle, info = opened
            identity = (info.st_dev, info.st_ino)
            if identity in seen:
                handle.close()
                continue
            seen.add(identity)
            try:
                lines.extend(_tail_lines(handle, info.st_size))
            except OSError:
                continue
            finally:
                handle.close()
        if not seen:
            continue
        tail = [line for line in lines[-LOG_LINE_LIMIT:] if not _ambiguous_password_record(line)]
        redacted_lines = [redact(line) for line in tail]
        text = "\n".join(redacted_lines)
        if redacted_lines:
            text += "\n"
        out[kind] = text
    return out


def _update_result(local_dir: Path, roots: list[Path]) -> Any | None:
    opened = _open_input(local_dir / "update-result.json", roots)
    if opened is None:
        return None
    handle, info = opened
    try:
        size = info.st_size
        if size > MAX_TOTAL_BYTES:
            return {"truncated": True, "original_bytes": size}
        raw = handle.read(MAX_TOTAL_BYTES + 1)
    except OSError:
        return None
    finally:
        handle.close()
    if len(raw) > MAX_TOTAL_BYTES:
        return {"truncated": True, "original_bytes": len(raw)}
    text = raw.decode("utf-8", errors="replace")
    try:
        return json.loads(text)
    except (TypeError, ValueError):
        return {"raw": text}


def _truncate_tail(text: str, max_bytes: int) -> bytes:
    raw = text.encode("utf-8")
    if len(raw) <= max_bytes:
        return raw
    if max_bytes <= 0:
        return b""
    tail = raw[-max_bytes:]
    newline = tail.find(b"\n")
    if 0 <= newline < len(tail) - 1:
        tail = tail[newline + 1 :]
    return tail.decode("utf-8", errors="ignore").encode("utf-8")


def _allocate(sizes: dict[str, int], budget: int) -> dict[str, int]:
    allocation: dict[str, int] = {}
    remaining, left = budget, dict(sizes)
    while left:
        share = max(0, remaining // len(left))
        small = [name for name, size in left.items() if size <= share]
        if not small:
            for name in left:
                allocation[name] = share
            break
        for name in small:
            allocation[name] = left.pop(name)
            remaining -= allocation[name]
    for name in sizes:
        allocation.setdefault(name, 0)
    return allocation


def _publish_without_replacing(temp_path: Path, dest: Path) -> None:
    try:
        os.link(temp_path, dest)
        return
    except FileExistsError:
        raise
    except OSError as exc:
        unsupported = {
            errno.EPERM,
            errno.EACCES,
            errno.EOPNOTSUPP,
            errno.ENOSYS,
            getattr(errno, "ENOTSUP", errno.EOPNOTSUPP),
        }
        if exc.errno not in unsupported:
            raise
    if os.name == "nt":
        os.rename(temp_path, dest)
        return
    fd = os.open(dest, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    os.close(fd)
    try:
        os.replace(temp_path, dest)
    except BaseException:
        try:
            dest.unlink()
        except OSError:
            pass
        raise


def _write_zip(dest: Path, entries: list[tuple[str, bytes]]) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    fd, temp_name = tempfile.mkstemp(prefix=f".{dest.name}.", suffix=".tmp", dir=str(dest.parent))
    os.close(fd)
    temp_path = Path(temp_name)
    try:
        with zipfile.ZipFile(temp_path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, data in entries:
                archive.writestr(name, data)
        _publish_without_replacing(temp_path, dest)
    finally:
        try:
            if temp_path.exists():
                temp_path.unlink()
        except OSError:
            pass


def export_bundle(
    dest_path: str | Path,
    extra_facts: dict[str, Any] | None = None,
    *,
    cfg=None,
    local_dir: str | Path | None = None,
) -> Path:
    """Write the diagnostics zip to `dest_path` and return it.

    Offline: no provider is called, no subprocess is launched, and no files
    outside the Heffy data folders are read. The total uncompressed size is
    capped at 20 MB. An existing destination is never replaced.
    """
    dest = Path(dest_path).expanduser()
    loaded = cfg is None
    if loaded:
        from .config import Config, ConfigError, load_config

        try:
            cfg = load_config(None, None)
        except ConfigError:
            cfg = Config()
        if "data_dir" not in getattr(cfg, "named", ()) and not os.environ.get("HEFFY_DATA_DIR"):
            from .home import home_dir

            cfg.data_dir = str(home_dir())
    data_dir = _absolute(cfg.data_dir)
    local = _absolute(local_dir) if local_dir is not None else _absolute(local_data_dir())
    roots = [local, data_dir]
    snapshot = _desktop_snapshot()
    settings_value = snapshot if snapshot is not None else _standalone_settings(cfg)
    doctor_cfg = _effective_config(cfg, snapshot)
    logs_text = _logs_text(roots)
    doctor_port = _doctor_port(snapshot, logs_text)

    update_value = _update_result(local, roots)
    metadata_count = 3 + (1 if update_value is not None else 0)
    headroom = min(_ZIP_HEADROOM, MAX_TOTAL_BYTES // 64)
    content_cap = max(1, MAX_TOTAL_BYTES - headroom)
    meta_budget = max(1, content_cap // (2 * metadata_count))

    entries: list[tuple[str, bytes]] = [
        ("facts.json", _fit_json(_facts(extra_facts), meta_budget)),
        ("settings-redacted.json", _fit_json(settings_value, meta_budget)),
        ("doctor.txt", _doctor_text(doctor_cfg, meta_budget, port=doctor_port)),
    ]
    if update_value is not None:
        entries.append(("update-result.json", _fit_json(update_value, meta_budget)))

    log_sizes = {kind: len(text.encode("utf-8")) for kind, text in logs_text.items()}
    used_meta = sum(len(data) for _, data in entries)
    remaining = max(0, content_cap - used_meta)
    allocation = _allocate(log_sizes, remaining)
    for kind, text in logs_text.items():
        entries.append((f"logs/{kind}.txt", _truncate_tail(text, allocation.get(kind, 0))))

    _write_zip(dest, entries)
    return dest
