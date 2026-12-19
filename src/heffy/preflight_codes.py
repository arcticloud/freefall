"""Stable installer/first-run preflight reason codes for `heffy-cli doctor`.

This is the doctor's mirror of `clients/windows-app/src/preflight.rs`: the
same reason codes, the same plain sentence and the same one action for each
problem. `tests/test_preflight_codes.py` parses the Rust source and fails if
either list changes alone.

`heffy-cli doctor --json` has a `compatibility` check built from these codes;
the doctor never prints file contents, paths or secrets, only this fixed
table and short fixed words.
"""

from __future__ import annotations

import os
import platform
import shutil
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

MIN_WINDOWS_BUILD = 10_240  # Windows 10 (1507); Windows 11 is build 22000+
MIN_FREE_DISK_BYTES = 2 * 1024 * 1024 * 1024
SETTINGS_FILE = "settings.json"
WEBVIEW2_CLIENT = r"{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
WEBVIEW2_PLACES = [
    ("HKLM", rf"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{WEBVIEW2_CLIENT}"),
    ("HKLM", rf"SOFTWARE\Microsoft\EdgeUpdate\Clients\{WEBVIEW2_CLIENT}"),
    ("HKCU", rf"Software\Microsoft\EdgeUpdate\Clients\{WEBVIEW2_CLIENT}"),
]

# Ordered exactly like `Code::name()` and `message()` in preflight.rs.
CODES: dict[str, tuple[str, str]] = {
    "unsupported_windows": (
        "Heffy needs Windows 10 or Windows 11, and this PC runs a different version of Windows.",
        "Install Heffy on a PC with Windows 10 or Windows 11, then start it again.",
    ),
    "unsupported_arch": (
        "Heffy needs a 64-bit x64 version of Windows, and this PC has a different processor type.",
        "Install Heffy on a PC with a 64-bit x64 processor, then start it again.",
    ),
    "s_mode": (
        "This PC is in S mode, which only allows apps from the Microsoft Store, so Heffy cannot run here.",
        "Open Settings > System > Activation, switch out of S mode, then install Heffy again.",
    ),
    "low_disk": (
        "This PC does not have enough free disk space to set up Heffy.",
        "Free at least 2 GB of space on the drive where Heffy is installed and saves your data, then start Heffy again.",
    ),
    "webview2_missing": (
        "Heffy needs the Microsoft Edge WebView2 Runtime to show its windows, and it is not installed on this PC.",
        "Install the Microsoft Edge WebView2 Runtime from Microsoft's website, then start Heffy again.",
    ),
    "heffy_running_blocks_upgrade": (
        "Heffy is still running, and it must be closed before it can be updated.",
        "Quit Heffy from its tray icon, then run the installer again.",
    ),
    "old_version_blocks_upgrade": (
        "A newer version of Heffy is already installed, so this older version cannot replace it.",
        "Start the newer installed version of Heffy from the Start menu, or uninstall it before installing this one.",
    ),
    "no_permission": (
        "Heffy does not have permission to write to its data folder, so it cannot save your settings.",
        "Start Heffy from the Start menu as your usual Windows user, or ask an administrator to repair the folder's permissions.",
    ),
    "uac_declined": (
        "Heffy needs your permission to finish installing, and the permission prompt was cancelled.",
        "Run the Heffy installer again and choose Yes when Windows asks for permission.",
    ),
}

_ARCHES = {
    "AMD64": "x64",
    "X86_64": "x64",
    "ARM64": "arm64",
    "AARCH64": "arm64",
    "X86": "x86",
    "I386": "x86",
    "I686": "x86",
}


@dataclass(frozen=True)
class Facts:
    """What the preflight saw. Tests build a ready PC and change one field."""

    windows_major: int = 10
    windows_build: int = 22_631
    arch: str = "x64"
    s_mode: bool = False
    free_disk_bytes: int = 8 * 1024 * 1024 * 1024
    disk_space_known: bool = True
    webview2_installed: bool = True
    heffy_running: bool = False
    old_version_blocks_upgrade: bool = False
    can_write_data_dir: bool = True
    uac_declined: bool = False
    first_run: bool = True


def message(code: str) -> tuple[str, str]:
    """(plain sentence, one action) for a reason code; KeyError if unknown."""
    return CODES[code]


def blocker(facts: Facts) -> str | None:
    """The first reason Heffy cannot run, or None when this PC is ready."""
    if facts.windows_major < 10 or (facts.windows_major == 10 and facts.windows_build < MIN_WINDOWS_BUILD):
        return "unsupported_windows"
    if facts.arch != "x64":
        return "unsupported_arch"
    if facts.s_mode:
        return "s_mode"
    if facts.first_run and facts.disk_space_known and facts.free_disk_bytes < MIN_FREE_DISK_BYTES:
        return "low_disk"
    if not facts.webview2_installed:
        return "webview2_missing"
    if not facts.can_write_data_dir:
        return "no_permission"
    if facts.uac_declined:
        return "uac_declined"
    if facts.heffy_running:
        return "heffy_running_blocks_upgrade"
    if facts.old_version_blocks_upgrade:
        return "old_version_blocks_upgrade"
    return None


def _heffy_dir(env_name: str) -> Path:
    base = os.environ.get(env_name, "")
    if not base:
        base = tempfile.gettempdir()
    return Path(base) / "Heffy"


def data_dir() -> Path:
    """The same destination as `settings::data_dir()`: `%APPDATA%\\Heffy`."""
    return _heffy_dir("APPDATA")


def local_dir() -> Path:
    """The same destination as `settings::local_dir()`: `%LOCALAPPDATA%\\Heffy`."""
    return _heffy_dir("LOCALAPPDATA")


def _windows_version() -> tuple[int, int]:
    version = sys.getwindowsversion()
    return int(version.major), int(version.build)


def _first_run() -> bool:
    return not (data_dir() / SETTINGS_FILE).exists()


def _s_mode_enabled() -> bool:
    try:
        import winreg

        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\CI\Policy") as key:
            value, _kind = winreg.QueryValueEx(key, "SkuPolicyRequired")
        return int(value) == 1
    except (OSError, ImportError, ValueError, TypeError):
        return False


def _valid_webview2_version(value: object) -> bool:
    """A real runtime version: 3 or 4 dot-separated ASCII numbers, positive
    first number, not all zeros. Rejects malformed and stale placeholders."""
    if not isinstance(value, str):
        return False
    text = value.strip()
    if not text or len(text) > 64:
        return False
    parts = text.split(".")
    if not 3 <= len(parts) <= 4:
        return False
    for part in parts:
        if not part or len(part) > 5 or not part.isascii() or not part.isdigit():
            return False
        try:
            int(part)
        except ValueError:
            return False
    return int(parts[0]) > 0


def _read_webview2_registry() -> list[object]:
    try:
        import winreg
    except ImportError:
        return []
    roots = {"HKLM": winreg.HKEY_LOCAL_MACHINE, "HKCU": winreg.HKEY_CURRENT_USER}
    values: list[object] = []
    for hive, path in WEBVIEW2_PLACES:
        try:
            with winreg.OpenKey(roots[hive], path) as key:
                value, _kind = winreg.QueryValueEx(key, "pv")
            values.append(value)
        except OSError:
            continue
    return values


def _webview2_installed(read=_read_webview2_registry) -> bool:
    return any(_valid_webview2_version(value) for value in read())


def _win_dir_writable(path: Path) -> bool:
    """Ask Windows whether this directory grants add-file access to this
    token, through the effective DACL (os.access only checks the read-only
    attribute on Windows). Opening an existing directory does not change it."""
    if not path.is_dir():
        return False
    try:
        import ctypes
        from ctypes import wintypes

        FILE_ADD_FILE = 0x0002
        FILE_SHARE_ALL = 0x00000001 | 0x00000002 | 0x00000004
        OPEN_EXISTING = 3
        FILE_FLAG_BACKUP_SEMANTICS = 0x02000000
        FILE_FLAG_OPEN_REPARSE_POINT = 0x00200000
        INVALID_HANDLE_VALUE = ctypes.c_void_p(-1).value
        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        create_file = kernel32.CreateFileW
        create_file.argtypes = [
            wintypes.LPCWSTR,
            wintypes.DWORD,
            wintypes.DWORD,
            wintypes.LPVOID,
            wintypes.DWORD,
            wintypes.DWORD,
            wintypes.HANDLE,
        ]
        create_file.restype = wintypes.HANDLE
        close_handle = kernel32.CloseHandle
        close_handle.argtypes = [wintypes.HANDLE]
        close_handle.restype = wintypes.BOOL
        handle = create_file(
            str(path),
            FILE_ADD_FILE,
            FILE_SHARE_ALL,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
        if handle is None or handle == INVALID_HANDLE_VALUE:
            return False
        close_handle(handle)
        return True
    except (OSError, AttributeError, ValueError):
        return False


def _dir_writable(path: Path) -> bool:
    if sys.platform == "win32":
        return _win_dir_writable(path)
    return os.access(path, os.W_OK)


def _writable_folder(target: Path | str | None = None, probe=None) -> bool:
    """Effective write permission on the real data folder destination. A
    regular file occupying the folder is refused, just as Rust's
    `create_dir_all` refuses it."""
    folder = Path(target) if target is not None else data_dir()
    check = probe or _dir_writable
    if folder.exists():
        return folder.is_dir() and bool(check(folder))
    for candidate in [folder, *folder.parents]:
        if candidate.exists():
            return candidate.is_dir() and bool(check(candidate))
    return False


def disk_destinations(data: Path | None = None, local: Path | None = None, exe_dir: Path | None = None) -> list[Path]:
    """The folders whose volumes are probed: roaming data, local data and the
    program folder, matching `preflight::disk_destinations`."""
    dirs = [data if data is not None else data_dir(), local if local is not None else local_dir()]
    install = exe_dir if exe_dir is not None else Path(sys.executable).resolve().parent
    dirs.append(install)
    return dirs


def _disk_space(destinations: list[Path], probe=None) -> tuple[int, bool]:
    """(minimum free bytes over destinations that answered, any answered).
    A failed probe is unknown, never reported as zero free space."""
    stat = probe or (lambda p: shutil.disk_usage(p).free)
    minimum: int | None = None
    for dest in destinations:
        existing = next((candidate for candidate in [dest, *dest.parents] if candidate.exists()), None)
        if existing is None:
            continue
        try:
            value = stat(existing)
        except OSError:
            continue
        if value is None:
            continue
        free = int(value)
        minimum = free if minimum is None else min(minimum, free)
    if minimum is None:
        return 0, False
    return minimum, True


def _live_disk() -> tuple[int, bool]:
    return _disk_space(disk_destinations())


@dataclass(frozen=True)
class Probes:
    """The live probe adapters, injectable so tests cover inspect() offline."""

    platform: str
    windows_version: object
    machine: object
    s_mode: object
    disk: object
    webview2: object
    writable: object
    first_run: object


def live_probes() -> Probes:
    return Probes(
        platform=sys.platform,
        windows_version=_windows_version,
        machine=platform.machine,
        s_mode=_s_mode_enabled,
        disk=_live_disk,
        webview2=_webview2_installed,
        writable=_writable_folder,
        first_run=_first_run,
    )


def inspect(probes: Probes | None = None) -> Facts | None:
    """Facts for this PC on Windows; None on other systems, where the
    Windows preflight does not apply."""
    p = probes if probes is not None else live_probes()
    if p.platform != "win32":
        return None
    major, build = p.windows_version()
    arch_name = _ARCHES.get((p.machine() or "").upper(), "other")
    free, known = p.disk()
    return Facts(
        windows_major=int(major),
        windows_build=int(build),
        arch=arch_name,
        s_mode=bool(p.s_mode()),
        free_disk_bytes=int(free),
        disk_space_known=bool(known),
        webview2_installed=bool(p.webview2()),
        # Installer/upgrade conditions: a running app is normal for doctor
        # and a declined permission prompt leaves no state to read later.
        heffy_running=False,
        old_version_blocks_upgrade=False,
        can_write_data_dir=bool(p.writable()),
        uac_declined=False,
        first_run=bool(p.first_run()),
    )


def _facts_or_inspect(facts: Facts | None) -> tuple[bool, Facts | None]:
    if facts is not None:
        return True, facts
    current = inspect()
    return current is not None, current


def doctor_lines(facts: Facts | None = None) -> list[str]:
    """Plain lines for `heffy-cli doctor`; only fixed words, no paths."""
    applicable, current = _facts_or_inspect(facts)
    if not applicable or current is None:
        return ["This Windows compatibility check does not apply on this system."]
    code = blocker(current)
    if code is None:
        return ["This PC meets Heffy's requirements."]
    sentence, action = message(code)
    return [f"{code}: {sentence}", f"Action: {action}"]


def doctor_fix(facts: Facts | None = None) -> str | None:
    """The one action for the first blocker, or None on a ready PC."""
    applicable, current = _facts_or_inspect(facts)
    if not applicable or current is None:
        return None
    code = blocker(current)
    return None if code is None else message(code)[1]
