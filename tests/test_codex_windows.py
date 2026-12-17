"""Finding a trusted Codex CLI on Windows: codex.exe or npm's codex.cmd,
trusted by the owner and ACL of the file and its folder (_win32.only_trusted_can_write).

The checks run against real ACLs set with icacls in a throwaway folder; no
real Codex runs."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest

from freefall import _win32
from freefall.providers import chatgpt

windows = pytest.mark.skipif(sys.platform != "win32", reason="Windows ACLs")
EVERYONE = "S-1-1-0"


def acl(folder: Path, *grants: str, inherit: bool = False) -> None:
    args = ["icacls", str(folder)] + ([] if inherit else ["/inheritance:r"])
    for g in grants:
        args += ["/grant:r" if not inherit else "/grant", g]
    subprocess.run(args, check=True, capture_output=True)


@pytest.fixture(autouse=True)
def _ignore_real_codex_install(monkeypatch):
    """Only the fake home's folders: a machine with Codex in Program Files\\nodejs must not find it."""
    real = chatgpt._candidate_dirs
    monkeypatch.setattr(chatgpt, "_candidate_dirs", lambda home: [d for d in real(home) if d.startswith(str(home))])


@pytest.fixture
def home(tmp_path):
    """A folder only this user can write, like a profile folder."""
    me = chatgpt._windows_sid()
    acl(tmp_path, f"*{me}:(OI)(CI)F")
    return tmp_path


def program(path: Path) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("@echo off\r\n", encoding="utf-8")
    return path


def test_program_names_follow_the_platform(monkeypatch):
    monkeypatch.setattr(sys, "platform", "win32")
    assert chatgpt.program_names("codex") == ["codex.exe", "codex.cmd"]
    monkeypatch.setattr(sys, "platform", "darwin")
    assert chatgpt.program_names("codex") == ["codex"]


def test_off_windows_nothing_is_trusted_by_acl(tmp_path):
    if sys.platform == "win32":
        pytest.skip("Windows answers from the real ACL")
    assert _win32.only_trusted_can_write(str(tmp_path)) is False


def test_owner_rights_is_an_entry_for_the_owner_never_an_owner():
    # Round 2 seam with S3 (f45b284): the same rule as the Rust port's
    # `trust::decide`. OWNER RIGHTS (S-1-3-4) may hold write rights in the
    # DACL, since it stands for the owner checked on its own, but it is
    # never an owner itself.
    me, users, write, read = "S-1-5-21-1-2-3-1001", "S-1-5-32-545", 0x2, 0x1200A9
    assert _win32.trusted_security(me, [(0x00, 0, write, "S-1-3-4")], me)
    assert not _win32.trusted_security("S-1-3-4", [], me)
    assert _win32.trusted_security("S-1-5-18", [], me)
    assert not _win32.trusted_security(me, [(0x00, 0, write, users)], me)
    # A deny entry or one for children only takes nothing away from the check.
    assert _win32.trusted_security(me, [(0x01, 0, write, users), (0x00, 0, read, users)], me)
    assert _win32.trusted_security(me, [(0x00, 0x08, write, users)], me)
    # An object entry, or a SID that cannot be named, is not understood.
    assert not _win32.trusted_security(me, [(0x05, 0, read, users)], me)
    assert not _win32.trusted_security(me, [(0x00, 0, write, None)], me)
    assert not _win32.trusted_security(None, [], me)


@windows
def test_the_user_sid_is_read_and_ownership_checks_are_available():
    sid = _win32.current_user_sid()
    assert sid and sid.startswith("S-1-5-")
    assert chatgpt.ownership_issue() is None


@windows
def test_a_folder_others_can_write_is_not_trusted(home):
    me = chatgpt._windows_sid()
    shared = home / "shared"
    shared.mkdir()
    assert _win32.only_trusted_can_write(str(shared), me)
    acl(shared, f"*{EVERYONE}:(OI)(CI)M", inherit=True)
    assert not _win32.only_trusted_can_write(str(shared), me)
    # Read and run only for everyone is fine.
    readable = home / "readable"
    readable.mkdir()
    acl(readable, f"*{EVERYONE}:(OI)(CI)RX", inherit=True)
    assert _win32.only_trusted_can_write(str(readable), me)
    assert not _win32.only_trusted_can_write(str(home / "missing"), me)


@windows
def test_system_folders_are_trusted():
    me = chatgpt._windows_sid()
    root = Path(chatgpt._windows_system_dirs()[0])
    assert _win32.only_trusted_can_write(str(root), me)
    assert _win32.only_trusted_can_write(str(root / "cmd.exe"), me)


@windows
def test_npm_shim_is_found_and_exe_wins(home):
    npm = home / "AppData/Roaming/npm"
    shim = program(npm / "codex.cmd")
    program(npm / "codex")  # npm's shell script for Git Bash: never run
    assert chatgpt.find_codex(None, env={"PATH": ""}, home=home) == str(shim)
    native = program(npm / "codex.exe")
    assert chatgpt.find_codex(None, env={"PATH": ""}, home=home) == str(native)
    # An explicit path must name something Windows runs.
    assert chatgpt.find_codex(SimpleNamespace(codex_bin=str(npm / "codex")), env={}, home=home) is None
    assert chatgpt.find_codex(SimpleNamespace(codex_bin=str(shim)), env={}, home=home) == str(shim)


@windows
def test_a_codex_others_can_replace_is_refused(home):
    tools = home / "tools"
    exe = program(tools / "codex.exe")
    assert chatgpt.trusted_executable(exe) == str(exe)
    acl(tools, f"*{EVERYONE}:(OI)(CI)M", inherit=True)
    assert chatgpt.trusted_executable(exe) is None
    assert chatgpt.find_codex(None, env={"PATH": str(tools)}, home=home / "nobody") is None


@windows
def test_codex_gets_windows_basics_and_no_keys(home):
    npm = home / "AppData/Roaming/npm"
    shim = program(npm / "codex.cmd")
    env = {
        "SystemRoot": r"C:\Windows",
        "USERPROFILE": str(home),
        "ComSpec": r"C:\Windows\System32\cmd.exe",
        "OPENAI_API_KEY": "sk-test-not-for-codex-0000",
        "FREEFALL_APP_KEYS": "OPENAI_API_KEY",
        "PATH": "",
    }
    child = chatgpt.child_env(str(shim), env, home)
    assert {"SystemRoot", "USERPROFILE", "ComSpec"} <= set(child)
    assert "OPENAI_API_KEY" not in child and "FREEFALL_APP_KEYS" not in child
    folders = child["PATH"].split(";")
    assert str(npm) in folders and any(f.lower().endswith("system32") for f in folders)
