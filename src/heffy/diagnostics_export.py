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
import tempfile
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
_PRIVATE_NAMES = frozenset(
    {
        "history.json",
        "memory.json",
        "app-notes.json",
        "tasks.sqlite",
        "settings.json",
        "routines.json",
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


def _doctor_text(cfg, max_bytes: int | None = None) -> bytes:
    from . import doctor_report

    port = 8765
    try:
        port = int(os.environ.get("HEFFY_PORT", "8765"))
    except ValueError:
        pass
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

    offline = {"ask": lambda _port: None, "port_open": lambda _port: False}
    try:
        if _sockets_available():
            result = doctor_report.report(cfg, port, ask=ask, check=check_without_refresh)
        else:
            result = doctor_report.report(cfg, port, check=check_without_refresh, **offline)
    except Exception:
        try:
            # No live brain or network: still produce the offline checks.
            result = doctor_report.report(cfg, port, check=check_without_refresh, **offline)
        except Exception as exc:
            result = {
                "schema": 1,
                "name": NAME.lower(),
                "version": __version__,
                "ok": False,
                "checks": {},
                "fixes": [f"The doctor report could not run ({type(exc).__name__})."],
            }
    return _fit_json(result, max_bytes) if max_bytes is not None else _json_bytes(result)


def _safe_file(path: Path, roots: list[Path]) -> Path | None:
    """`path` resolved, only when it is the expected regular file inside a root.

    Symlinks must point at the same file name in the same real folder, and
    hardlink aliases of known private files (history, memory, notes) are skipped.
    """
    expected = path.expanduser()
    try:
        resolved_roots = [root.expanduser().resolve() for root in roots]
        resolved = expected.resolve(strict=True)
        parent_real = expected.parent.resolve(strict=True)
    except (OSError, RuntimeError):
        return None
    if not any(resolved.is_relative_to(root) for root in resolved_roots):
        return None
    if resolved.parent != parent_real or resolved.name.casefold() != expected.name.casefold():
        return None
    if not resolved.is_file():
        return None
    try:
        target = resolved.stat()
        if getattr(target, "st_nlink", 1) > 1 and getattr(target, "st_ino", 0):
            for root in resolved_roots:
                for folder in (root, root / "logs", root / "updates"):
                    for name in _PRIVATE_NAMES:
                        candidate = folder / name
                        try:
                            if not candidate.exists() or candidate.resolve() == resolved:
                                continue
                            other = candidate.stat()
                        except OSError:
                            continue
                        if (other.st_dev, other.st_ino) == (target.st_dev, target.st_ino):
                            return None
    except OSError:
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
    size = path.stat().st_size
    # Read a bounded tail of the file: earlier bytes cannot fit the 20 MB cap anyway.
    read_cap = max(MAX_TOTAL_BYTES * 2 + 64 * 1024, 64 * 1024)
    start = max(0, size - read_cap)
    with open(path, "rb") as handle:
        if start:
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


def _update_result(local_dir: Path, roots: list[Path]) -> Any | None:
    resolved = _safe_file(local_dir / "update-result.json", roots)
    if resolved is None:
        return None
    try:
        size = resolved.stat().st_size
    except OSError:
        return None
    if size > MAX_TOTAL_BYTES:
        return {"truncated": True, "original_bytes": size}
    try:
        raw = resolved.read_bytes()
    except OSError:
        return None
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


def _write_zip(dest: Path, entries: list[tuple[str, bytes]]) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    fd, temp_name = tempfile.mkstemp(prefix=f".{dest.name}.", suffix=".tmp", dir=str(dest.parent))
    os.close(fd)
    temp_path = Path(temp_name)
    try:
        with zipfile.ZipFile(temp_path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, data in entries:
                archive.writestr(name, data)
        os.replace(temp_path, dest)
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

    update_value = _update_result(local, roots)
    metadata_count = 3 + (1 if update_value is not None else 0)
    headroom = min(_ZIP_HEADROOM, MAX_TOTAL_BYTES // 64)
    content_cap = max(1, MAX_TOTAL_BYTES - headroom)
    meta_budget = max(1, content_cap // (2 * metadata_count))

    entries: list[tuple[str, bytes]] = [
        ("facts.json", _fit_json(_facts(extra_facts), meta_budget)),
        ("settings-redacted.json", _fit_json(redact_settings(cfg.public_dict()), meta_budget)),
        ("doctor.txt", _doctor_text(cfg, meta_budget)),
    ]
    if update_value is not None:
        entries.append(("update-result.json", _fit_json(update_value, meta_budget)))

    logs_text = _logs_text(roots)
    log_sizes = {kind: len(text.encode("utf-8")) for kind, text in logs_text.items()}
    used_meta = sum(len(data) for _, data in entries)
    remaining = max(0, content_cap - used_meta)
    allocation = _allocate(log_sizes, remaining)
    for kind, text in logs_text.items():
        entries.append((f"logs/{kind}.txt", _truncate_tail(text, allocation.get(kind, 0))))

    _write_zip(dest, entries)
    return dest
