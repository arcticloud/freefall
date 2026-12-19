"""Local-first diagnostics bundle: one zip with facts, redacted settings,
the doctor report, recent redacted logs and the last update result.

Nothing leaves this computer until the person chooses to share the zip.
"""

from __future__ import annotations

import json
import os
import platform
import re
import sys
import zipfile
from collections import deque
from pathlib import Path
from typing import Any

from . import __version__
from .brand import NAME
from .redact import redact

MAX_TOTAL_BYTES = 20 * 1024 * 1024
LOG_LINE_LIMIT = 2000
_ZIP_HEADROOM = 64 * 1024
_MASK = "[redacted]"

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


def _install_mode() -> str:
    mode = os.environ.get("HEFFY_INSTALL_MODE")
    if mode:
        return mode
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


def _redact_value(value: Any, field: str | None = None) -> Any:
    if field is not None and _is_sensitive_field(field) and value not in (None, "", [], {}):
        return _MASK
    if isinstance(value, dict):
        return {str(k): _redact_value(v, str(k)) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_redact_value(v) for v in value]
    if isinstance(value, str):
        return redact(value)
    return value


def redact_settings(settings: dict[str, Any]) -> dict[str, Any]:
    """A settings dict with key/token/password/card fields masked and text scrubbed."""
    redacted = _redact_value(settings)
    # Also scrub secret shapes that sit inside ordinary-looking fields.
    return json.loads(redact(json.dumps(redacted, ensure_ascii=False)))


def _json_bytes(value: Any) -> bytes:
    redacted = _redact_value(value)
    text = json.dumps(redacted, ensure_ascii=False, indent=2)
    return (redact(text) + "\n").encode("utf-8")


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


def _doctor_text(cfg) -> bytes:
    from .doctor_report import report

    port = 8765
    try:
        port = int(os.environ.get("HEFFY_PORT", "8765"))
    except ValueError:
        pass
    offline = {"ask": lambda _port: None, "port_open": lambda _port: False}
    try:
        result = report(cfg, port) if _sockets_available() else report(cfg, port, **offline)
    except Exception:
        try:
            # No live brain or network: still produce the offline checks.
            result = report(cfg, port, **offline)
        except Exception as exc:
            result = {
                "schema": 1,
                "name": NAME.lower(),
                "version": __version__,
                "ok": False,
                "checks": {},
                "fixes": [f"The doctor report could not run ({type(exc).__name__})."],
            }
    return _json_bytes(result)


def _safe_file(path: Path, roots: list[Path]) -> Path | None:
    """`path` resolved, only when it is a regular file inside one of `roots`."""
    try:
        resolved_roots = [root.expanduser().resolve() for root in roots]
        resolved = path.expanduser().resolve(strict=True)
    except (OSError, RuntimeError):
        return None
    if not any(resolved == root or resolved.is_relative_to(root) for root in resolved_roots):
        return None
    if not resolved.is_file():
        return None
    return resolved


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


def _tail_lines(path: Path, limit: int = LOG_LINE_LIMIT) -> list[str]:
    lines: deque[str] = deque(maxlen=limit)
    with open(path, "r", encoding="utf-8", errors="replace") as handle:
        for line in handle:
            lines.append(line.rstrip("\r\n"))
    return list(lines)


def _logs_text(roots: list[Path]) -> dict[str, str]:
    out: dict[str, str] = {}
    for kind, paths in _log_candidates(roots).items():
        seen: set[Path] = set()
        lines: list[str] = []
        for path in paths:
            resolved = _safe_file(path, roots)
            if resolved is None or resolved in seen:
                continue
            seen.add(resolved)
            try:
                lines.extend(_tail_lines(resolved))
            except OSError:
                continue
        if not seen:
            continue
        tail = lines[-LOG_LINE_LIMIT:]
        redacted_lines = [redact(line) for line in tail]
        text = "\n".join(redacted_lines)
        if redacted_lines:
            text += "\n"
        out[kind] = text
    return out


def _update_result(local_dir: Path, roots: list[Path]) -> bytes | None:
    resolved = _safe_file(local_dir / "update-result.json", roots)
    if resolved is None:
        return None
    try:
        raw = resolved.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None
    text = "".join(redact(line) for line in raw.splitlines(keepends=True))
    if raw and not raw.splitlines(keepends=True):
        text = redact(raw)
    return text.encode("utf-8")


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


def export_bundle(
    dest_path: str | Path,
    extra_facts: dict[str, Any] | None = None,
    *,
    cfg=None,
    local_dir: str | Path | None = None,
) -> Path:
    """Write the diagnostics zip to `dest_path` and return it.

    Offline: no provider is called, and no files outside the Heffy data
    folders are read. The total uncompressed size is capped at 20 MB.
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
    data_dir = Path(cfg.data_dir).expanduser()
    local = Path(local_dir).expanduser() if local_dir is not None else local_data_dir()
    roots = [local, data_dir]

    settings = redact_settings(cfg.public_dict())
    entries: list[tuple[str, bytes]] = [
        ("facts.json", _json_bytes(_facts(extra_facts))),
        ("settings-redacted.json", _json_bytes(settings)),
        ("doctor.txt", _doctor_text(cfg)),
    ]
    update_result = _update_result(local, roots)
    if update_result is not None:
        entries.append(("update-result.json", update_result))

    logs_text = _logs_text(roots)
    log_sizes = {kind: len(text.encode("utf-8")) for kind, text in logs_text.items()}

    headroom = min(_ZIP_HEADROOM, MAX_TOTAL_BYTES // 64)
    content_cap = max(1, MAX_TOTAL_BYTES - headroom)
    fixed_total = sum(len(data) for _, data in entries)
    if fixed_total > content_cap:
        # Shrink the update result first; facts, settings and doctor stay whole.
        excess = fixed_total - content_cap
        for index in range(len(entries) - 1, 2, -1):
            name, data = entries[index]
            if excess <= 0:
                break
            cut = min(excess, len(data))
            entries[index] = (name, data[: len(data) - cut])
            excess -= cut
        fixed_total = sum(len(data) for _, data in entries)
    remaining = max(0, content_cap - fixed_total)
    allocation = _allocate(log_sizes, remaining)
    for kind, text in logs_text.items():
        entries.append((f"logs/{kind}.txt", _truncate_tail(text, allocation.get(kind, 0))))

    dest.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(dest, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for name, data in entries:
            archive.writestr(name, data)
    return dest
