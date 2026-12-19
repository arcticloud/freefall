"""Stable installer/first-run preflight reason codes for `heffy-cli doctor`.

This is the doctor's mirror of `clients/windows-app/src/preflight.rs`: the
same reason codes, the same plain sentence and the same one action for each
problem. `tests/test_preflight_codes.py` parses the Rust source and fails if
either list changes alone.

The doctor prints a Compatibility line with the code, the sentence and the
action when this PC does not meet Heffy's requirements. On a ready PC it
prints one short line and adds no question, click or fix. Diagnostics contain
only this fixed table, never file contents, paths or secrets.
"""

from __future__ import annotations

import os
import platform
import shutil
import sys
from dataclasses import dataclass

MIN_WINDOWS_BUILD = 10_240  # Windows 10 (1507); Windows 11 is build 22000+
MIN_FREE_DISK_BYTES = 2 * 1024 * 1024 * 1024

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
        "Free at least 2 GB of space on the C: drive, then start Heffy again.",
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
    webview2_installed: bool = True
    heffy_running: bool = False
    old_version_blocks_upgrade: bool = False
    can_write_data_dir: bool = True
    uac_declined: bool = False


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
    if facts.free_disk_bytes < MIN_FREE_DISK_BYTES:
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


def _s_mode_enabled() -> bool:
    try:
        import winreg

        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\CI\Policy") as key:
            value, _kind = winreg.QueryValueEx(key, "SkuPolicyRequired")
        return int(value) == 1
    except (OSError, ImportError, ValueError, TypeError):
        return False


def _webview2_installed() -> bool:
    try:
        import winreg
    except ImportError:
        return False
    client = r"{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
    places = [
        (winreg.HKEY_LOCAL_MACHINE, rf"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{client}"),
        (winreg.HKEY_LOCAL_MACHINE, rf"SOFTWARE\Microsoft\EdgeUpdate\Clients\{client}"),
        (winreg.HKEY_CURRENT_USER, rf"Software\Microsoft\EdgeUpdate\Clients\{client}"),
    ]
    for root, path in places:
        try:
            with winreg.OpenKey(root, path) as key:
                value, _kind = winreg.QueryValueEx(key, "pv")
        except OSError:
            continue
        text = str(value).strip()
        if text and text != "0.0.0.0":
            return True
    return False


def _writable_folder() -> bool:
    # Read-only check: doctor must never create or change the real Heffy data
    # folder. It checks the folder if it exists, else its roaming parent.
    appdata = os.environ.get("APPDATA", "")
    if not appdata:
        return True
    folder = os.path.join(appdata, "Heffy")
    target = folder if os.path.isdir(folder) else appdata
    return os.path.isdir(target) and os.access(target, os.W_OK)


def inspect() -> Facts | None:
    """Facts for this PC on Windows; None on other systems, where the
    Windows preflight does not apply."""
    if sys.platform != "win32":
        return None
    version = sys.getwindowsversion()
    arch_name = _ARCHES.get(platform.machine().upper(), "other")
    drive = os.environ.get("SystemDrive", "C:") + "\\"
    try:
        free = shutil.disk_usage(drive).free
    except OSError:
        free = 0
    return Facts(
        windows_major=int(version.major),
        windows_build=int(version.build),
        arch=arch_name,
        s_mode=_s_mode_enabled(),
        free_disk_bytes=int(free),
        webview2_installed=_webview2_installed(),
        # Installer/upgrade conditions: a running app is normal for doctor
        # and a declined permission prompt leaves no state to read later.
        heffy_running=False,
        old_version_blocks_upgrade=False,
        can_write_data_dir=_writable_folder(),
        uac_declined=False,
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
