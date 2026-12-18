"""scripts/install.ps1, offline: a fake GitHub release served on 127.0.0.1
and a stand-in for the Windows Installer, so nothing is installed.

The harness loads the script's functions (everything but its last line,
`Install-Heffy`), replaces Invoke-HeffyMsi with a recorder and Start-Process
with a tripwire, and runs Install-Heffy against the fake release. It runs in
every PowerShell found here: Windows PowerShell 5.1 (what `irm | iex` gets on
a fresh Windows) and PowerShell 7.
"""

from __future__ import annotations

import functools
import hashlib
import http.server
import json
import os
import re
import shutil
import subprocess
import threading
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "install.ps1"
ASSET = "Heffy-windows-x64.msi"

SHELLS = [s for s in (shutil.which("powershell"), shutil.which("pwsh")) if s]
pytestmark = pytest.mark.skipif(not SHELLS, reason="no PowerShell here")

HARNESS = r"""
param([string] $Script, [string] $Base, [string] $Log, [int] $MsiExit)
$ErrorActionPreference = 'Stop'
$lines = [IO.File]::ReadAllText($Script).TrimEnd() -split "`r?`n"
if ($lines[-1] -ne 'Install-Heffy') { throw 'install.ps1 must end with Install-Heffy' }
. ([scriptblock]::Create(($lines[0..($lines.Count - 2)] -join "`n")))
function Start-Process { throw 'the test must never start a real program' }
$script:calls = @()
function Invoke-HeffyMsi {
    param([string] $Msi)
    $locked = $false
    try { $f = [IO.File]::Open($Msi, 'Open', 'ReadWrite', 'ReadWrite'); $f.Dispose() } catch { $locked = $true }
    $deletable = $true
    try { [IO.File]::Delete($Msi) } catch { $deletable = $false }
    $sha = [Security.Cryptography.SHA256]::Create()
    $f = [IO.File]::Open($Msi, 'Open', 'Read', 'ReadWrite')
    try { $hex = -join ($sha.ComputeHash($f) | ForEach-Object { $_.ToString('x2') }) } finally { $f.Dispose() }
    $script:calls += @{ msi = $Msi; locked = $locked; deletable = $deletable; sha = $hex }
    return $MsiExit
}
$result = @{ error = $null; output = '' }
try {
    $result.output = (Install-Heffy -BaseUrl $Base 6>&1 | Out-String)
} catch {
    $result.error = $_.Exception.Message
}
$result.calls = @($script:calls)
[IO.File]::WriteAllText($Log, ($result | ConvertTo-Json -Depth 4), [Text.UTF8Encoding]::new($false))
"""


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


@pytest.fixture
def release(tmp_path):
    """(folder served as a release, its base URL); stopped after the test."""
    folder = tmp_path / "release"
    folder.mkdir()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(folder)))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    yield folder, f"http://127.0.0.1:{server.server_address[1]}"
    server.shutdown()
    server.server_close()


def publish(folder: Path, msi: bytes, sums: str | None = None) -> str:
    (folder / ASSET).write_bytes(msi)
    digest = hashlib.sha256(msi).hexdigest()
    if sums is None:
        sums = f"{'0' * 64}  Heffy-other.msi\n{digest}  {ASSET}\n"
    (folder / "SHA256SUMS").write_text(sums.replace("{digest}", digest), encoding="ascii", newline="\n")
    return digest


def install(shell, tmp_path, base, msi_exit=0):
    harness = tmp_path / "harness.ps1"
    harness.write_text(HARNESS, encoding="ascii")
    log = tmp_path / "log.json"
    temp = tmp_path / "temp"
    temp.mkdir(exist_ok=True)
    env = {**os.environ, "TEMP": str(temp), "TMP": str(temp)}
    env.pop("HEFFY_VERSION", None)
    env.pop("PSModulePath", None)  # each PowerShell finds its own modules, as in a fresh terminal
    run = subprocess.run(
        [shell, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(harness),
         "-Script", str(SCRIPT), "-Base", base, "-Log", str(log), "-MsiExit", str(msi_exit)],
        env=env, capture_output=True, text=True, timeout=180,
    )
    assert log.exists(), run.stderr + run.stdout
    result = json.loads(log.read_text(encoding="utf-8-sig"))
    result["calls"] = result.get("calls") or []
    if isinstance(result["calls"], dict):
        result["calls"] = [result["calls"]]
    assert not list(temp.iterdir()), "the download folder is removed"
    return result


@pytest.mark.parametrize("shell", SHELLS)
def test_a_checked_installer_is_run_locked_and_the_next_step_printed(shell, tmp_path, release):
    folder, base = release
    digest = publish(folder, os.urandom(4096))
    r = install(shell, tmp_path, base)
    assert r["error"] is None, r
    (call,) = r["calls"]
    assert call["sha"].lower() == digest
    assert call["locked"] and not call["deletable"], "nothing may change the file between the check and the install"
    assert Path(call["msi"]).name == ASSET
    assert "matches SHA256SUMS" in r["output"]
    assert "heffy-cli.exe`\" doctor" not in r["output"] and 'heffy-cli.exe" doctor' in r["output"]
    assert "mcp --print-config" in r["output"]


@pytest.mark.parametrize("shell", SHELLS)
def test_a_wrong_hash_installs_nothing(shell, tmp_path, release):
    folder, base = release
    publish(folder, b"the real installer", sums=f"{'a' * 64}  {ASSET}\n")
    r = install(shell, tmp_path, base)
    assert r["calls"] == []
    assert "does not match SHA256SUMS" in r["error"] and "nothing was installed" in r["error"]


@pytest.mark.parametrize(
    "sums",
    [
        "{digest}  Heffy-other.msi\n",  # the installer is not listed
        "{digest}  " + ASSET + "\n{digest}  " + ASSET + "\n",  # listed twice
        "{digest}" + ASSET + "\n",  # malformed line
        "{digest}  ./" + ASSET + ".bak\n",
    ],
)
def test_sha256sums_must_list_the_installer_exactly_once(tmp_path, release, sums):
    folder, base = release
    publish(folder, b"msi", sums=sums)
    r = install(SHELLS[0], tmp_path, base)
    assert r["calls"] == [] and "exactly once" in r["error"], r


def test_star_lines_and_crlf_are_read(tmp_path, release):
    folder, base = release
    publish(folder, b"msi bytes", sums="{digest} *" + ASSET + "\r\n")
    r = install(SHELLS[0], tmp_path, base)
    assert r["error"] is None and len(r["calls"]) == 1, r


def test_no_release_yet_says_so(tmp_path, release):
    _, base = release
    r = install(SHELLS[0], tmp_path, base)
    assert r["calls"] == [] and "no published Heffy release" in r["error"], r


@pytest.mark.parametrize("code, words", [(1602, "cancelled"), (1223, "Administrator rights"), (1603, "code 1603")])
def test_a_failed_or_cancelled_install_is_reported(tmp_path, release, code, words):
    folder, base = release
    publish(folder, b"msi")
    r = install(SHELLS[0], tmp_path, base, msi_exit=code)
    assert len(r["calls"]) == 1 and words in r["error"], r


def test_only_github_or_this_computer_is_a_source(tmp_path):
    for base in ("http://github.com/arcticloud/heffy", "https://example.com/x", "http://localhost:1", "file:///C:/x"):
        r = install(SHELLS[0], tmp_path, base)
        assert r["calls"] == [] and "Refusing to download" in r["error"], (base, r)


def run_ps(code: str) -> subprocess.CompletedProcess:
    lines = SCRIPT.read_text(encoding="utf-8").rstrip().splitlines()[:-1]
    prelude = "\n".join(lines)
    env = {k: v for k, v in os.environ.items() if k != "PSModulePath"}
    return subprocess.run(
        [SHELLS[0], "-NoProfile", "-NonInteractive", "-Command", "-"],
        env=env,
        input=prelude + "\n$ErrorActionPreference='Stop'\n" + code,
        capture_output=True, text=True, timeout=120,
    )


def test_release_urls():
    out = run_ps(
        "Get-HeffyReleaseUrl ''; Get-HeffyReleaseUrl 'v0.2.0'; Get-HeffyReleaseUrl '0.3.1';"
        "try { Get-HeffyReleaseUrl 'v1; calc' } catch { 'refused' }"
    )
    assert out.stdout.split() == [
        "https://github.com/arcticloud/heffy/releases/latest/download",
        "https://github.com/arcticloud/heffy/releases/download/v0.2.0",
        "https://github.com/arcticloud/heffy/releases/download/v0.3.1",
        "refused",
    ], out.stderr


def test_the_script_runs_no_other_code_and_changes_no_network_setting():
    text = SCRIPT.read_text(encoding="utf-8")
    code = "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))
    for banned in (
        r"\biex\b",
        r"Invoke-Expression",
        r"-Proxy",
        r"SecurityProtocol",
        r"ServerCertificateValidationCallback",
        r"SkipCertificateCheck",
        r"DownloadString",
        r"ExecutionPolicy",
        r"\[scriptblock\]",
    ):
        assert not re.search(banned, code, re.IGNORECASE), banned
    assert text.isascii()
    assert text.rstrip().splitlines()[-1] == "Install-Heffy"
