"""The Windows test stand recipe and its smoke script.

The doc tells a new contributor how to prepare a clean Windows 11 machine,
install a release MSI, walk the name to request to done path, find the logs
and reset the machine. The smoke script checks an install, never reads API
keys and only reaches the network for the optional release download. It
cannot run fully on Linux, but its -DryRun path must work wherever pwsh is.
"""

from __future__ import annotations

import re
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "windows" / "smoke.ps1"
DOC = ROOT / "docs" / "testing" / "windows-stand.md"
README = ROOT / "clients" / "windows" / "README.md"


def test_the_stand_doc_and_smoke_script_exist_and_are_linked():
    assert SCRIPT.is_file()
    assert DOC.is_file()
    readme = README.read_text(encoding="utf-8")
    assert "[the Windows test stand guide](../../docs/testing/windows-stand.md)" in readme
    assert (README.parent / "../../docs/testing/windows-stand.md").resolve() == DOC.resolve()


def test_the_doc_covers_the_stand_steps_and_the_smoke_path():
    text = DOC.read_text(encoding="utf-8")
    for want in (
        "Windows 11",
        "Hyper-V",
        "snapshot",
        "GitHub Actions",
        "VPS",
        "Heffy-windows-x64.msi",
        "%LOCALAPPDATA%",
        "%APPDATA%",
        "app.log",
        "brain.log",
        "smoke.ps1",
        "-DryRun",
        "-Download",
        "-Uninstall",
        "open Notepad",
        "Asking",
        "Done",
        "needs real hardware",
        "Reset the VM",
    ):
        assert want in text, want
    # Text for people stays plain: no em dash or marketing filler.
    assert "\u2014" not in text
    for word in ("seamless", "powerful", "revolutionary", "leverage"):
        assert word not in text.lower()
    # The old project name is built from pieces so this test has no occurrence.
    assert ("free" + "fall") not in text.lower()


def test_the_smoke_script_has_the_safety_and_check_contract():
    text = SCRIPT.read_text(encoding="utf-8")
    assert "Set-StrictMode -Version Latest" in text
    assert "$ErrorActionPreference = 'Stop'" in text
    assert "[switch] $DryRun" in text
    assert "-DryRun" in text
    assert "Invoke-Expression" not in text
    assert "Invoke-RestMethod" not in text
    assert "Start-BitsTransfer" not in text
    # Only the GitHub release download uses the network.
    assert text.count("Invoke-WebRequest") == 2
    assert "github.com/arcticloud/heffy/releases/latest/download" in text
    # Checks for version, process, doctor, logs and uninstall.
    for want in ("DisplayVersion", "heffy.exe", "doctor", "Heffy\\logs", ".log", "ERROR", "Uninstall"):
        assert want in text, want
    # Never reads keys or Credential Manager.
    assert "API_KEY" not in text
    assert "Credential" not in text
    assert "cmdkey" not in text


def test_the_smoke_script_has_no_hardcoded_user_or_install_paths():
    text = SCRIPT.read_text(encoding="utf-8")
    assert not re.search(r"[A-Za-z]:\\Users\\", text)
    assert not re.search(r"/home/", text)
    assert "C:\\Program Files" not in text
    assert "AppData" not in text
    # The install and data folders come from the environment.
    assert "$env:ProgramFiles" in text
    assert "$env:LOCALAPPDATA" in text


@pytest.mark.skipif(shutil.which("pwsh") is None, reason="pwsh is not installed on this runner")
def test_the_smoke_script_dry_run_exits_zero():
    run = subprocess.run(
        [shutil.which("pwsh"), "-NoProfile", "-File", str(SCRIPT), "-DryRun"],
        capture_output=True,
        text=True,
        timeout=60,
    )
    assert run.returncode == 0, run.stderr + run.stdout
    assert "dry run" in run.stdout.lower()
    assert "Would" in run.stdout
