"""The Windows test stand recipe and its smoke script.

The doc tells a new contributor how to prepare a clean Windows 11 machine,
get the MSI on the current stand, install it before onboarding, finish the
separate Demo, typed and voice checks, prepare the offline run, find the logs
and reset the machine. The smoke script enforces the offline Demo setup and a
fresh-process log run boundary. It cannot run fully on Linux, but its -DryRun
path and its log slice helper must work wherever pwsh is.
"""

from __future__ import annotations

import json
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
        "-ReleaseTag",
        "-MsiPath",
        "-ExpectedSha256",
        "-Uninstall",
        "release not found",
        "build-msi.ps1",
        "release-msi",
        "offline",
        "network adapter",
        "fake:demo",
        "Demo model",
        "open Notepad",
        "Typed launch",
        "Talk key",
        "Wake word",
        "Heard: open Notepad",
        "Asking",
        "Done",
        "tested run boundary",
        "needs real hardware",
        "Reset the VM",
        "SmartScreen",
        "verified artifact",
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
    # Only the tagged GitHub release download uses the network.
    assert text.count("Invoke-WebRequest") == 2
    assert "github.com/arcticloud/heffy/releases/download/" in text
    assert "$ReleaseTag" in text
    assert "releases/latest/download" not in text
    # Install-only first, then separate onboarded offline check.
    assert "[string] $MsiPath" in text
    assert "[string] $ExpectedSha256" in text
    assert "exit 0" in text
    assert "GetIsNetworkAvailable" in text
    assert 'provider.StartsWith("fake:")' in text
    assert "Stop-InstalledHeffy" in text
    assert "Read-LogRunSlice" in text
    assert "no log lines were written after the run boundary" in text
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


@pytest.mark.skipif(shutil.which("pwsh") is None, reason="pwsh is not installed on this runner")
def test_the_log_run_slice_ignores_old_errors_and_counts_only_new_lines(tmp_path):
    """Representative boundary test: an unchanged old log yields zero lines,
    a fresh line passes, an appended ERROR is caught, and rotation is handled."""
    logs = tmp_path / "logs"
    logs.mkdir()
    app = logs / "app.log"
    old = b"ERROR old line\n"
    app.write_bytes(old)
    ps = (
        f'. "{SCRIPT.as_posix()}"; '
        f'$log = "{app.as_posix()}"; '
        f'$dir = Split-Path -Parent $log; '
        f'$snap = @{{ $log = {len(old)}L }}; '
        "$none = Read-LogRunSlice -LogDir $dir -Snapshot $snap; "
        f'[IO.File]::AppendAllText($log, "new clean line`n"); '
        "$clean = Read-LogRunSlice -LogDir $dir -Snapshot $snap; "
        f'[IO.File]::AppendAllText($log, "ERROR new line`n"); '
        "$bad = Read-LogRunSlice -LogDir $dir -Snapshot $snap; "
        f'[IO.File]::WriteAllText($log, "fresh after rotation`n"); '
        "$rot = Read-LogRunSlice -LogDir $dir -Snapshot $snap; "
        "[pscustomobject]@{ "
        "no_new = $none.Lines; clean = $clean.Lines; clean_errors = @($clean.Errors).Count; "
        "bad_lines = $bad.Lines; bad_errors = @($bad.Errors).Count; "
        "rotation = $rot.Lines } | ConvertTo-Json -Compress"
    )
    run = subprocess.run(
        [shutil.which("pwsh"), "-NoProfile", "-Command", ps],
        capture_output=True,
        text=True,
        timeout=60,
    )
    assert run.returncode == 0, run.stderr + run.stdout
    got = json.loads(run.stdout.strip())
    assert got == {
        "no_new": 0,
        "clean": 1,
        "clean_errors": 0,
        "bad_lines": 2,
        "bad_errors": 1,
        "rotation": 1,
    }, got
