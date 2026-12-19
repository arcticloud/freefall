"""build-msi.ps1's optional Authenticode signing, without a certificate, a
token, Azure or the real signtool: the signing block runs on its own with a
fake signtool that records its arguments, and Windows' signature check and
the certificate store are stand-ins. The MSI is never built."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
from msi_cargo_fixture import cargo_messages

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "clients/windows/packaging/build-msi.ps1"
THUMB = "AB" * 20
PS = shutil.which("pwsh") or shutil.which("powershell.exe")

pytestmark = pytest.mark.skipif(sys.platform != "win32" or not PS, reason="needs Windows PowerShell")

# Stand-ins, defined after the block so they win over its store lookup and
# over the cmdlet (a PowerShell function shadows a cmdlet of the same name).
STUBS = r"""
function Find-SignCert([string] $Thumbprint, [bool] $Machine) {
  if ($env:CERT -eq 'none') { return $null }
  $global:StoreAsked = if ($Machine) { 'machine' } else { 'user' }
  $Eku = if ($env:CERT -eq 'not-code') { '1.3.6.1.5.5.7.3.1' } else { '1.3.6.1.5.5.7.3.3' }
  [pscustomobject] @{
    HasPrivateKey = ($env:CERT -ne 'no-key')
    EnhancedKeyUsageList = @([pscustomobject] @{ ObjectId = $Eku })
    NotBefore = (Get-Date).AddDays(-10)
    NotAfter = if ($env:CERT -eq 'expired') { (Get-Date).AddDays(-1) } else { (Get-Date).AddDays(300) }
  }
}
function Get-AuthenticodeSignature([string] $LiteralPath) {
  [pscustomobject] @{
    Status = if ($env:SIG -eq 'unsigned') { 'NotSigned' } else { 'Valid' }
    TimeStamperCertificate = if ($env:SIG -eq 'no-timestamp') { $null } else { 'tsa' }
    SignerCertificate = [pscustomobject] @{ Thumbprint = if ($env:SIG -eq 'other') { 'CD' * 20 } else { $env:THUMB } }
  }
}
"""


def block() -> str:
    text = SCRIPT.read_text(encoding="utf-8")
    m = re.search(r"^# >>> signing.*?^# <<< signing$", text, re.S | re.M)
    assert m, "the signing block markers are gone from build-msi.ps1"
    return m.group(0)


@pytest.fixture
def run(tmp_path):
    """Run PowerShell `body` after the signing block and the stand-ins."""
    lib = tmp_path / "sign-block.ps1"
    lib.write_text(block() + "\n" + STUBS, encoding="utf-8")
    tool = tmp_path / "signtool.cmd"
    log = tmp_path / "signtool.log"
    tool.write_text(
        '@echo off\r\necho %*>>"%SIGNLOG%"\r\nif "%1"=="sign" exit /b %SIGN_EXIT%\r\nexit /b %VERIFY_EXIT%\r\n'
    )
    files = [tmp_path / "stage" / "heffy.exe", tmp_path / "stage" / "heffy-cli.exe"]
    files[0].parent.mkdir()
    for f in files:
        f.write_bytes(b"MZ fixture")

    def go(body: str, **env):
        script = tmp_path / "go.ps1"
        script.write_text(
            "$ErrorActionPreference = 'Stop'\nSet-StrictMode -Version Latest\n. $env:LIB\n" + body + "\n",
            encoding="utf-8",
        )
        e = {
            **os.environ,
            "LIB": str(lib),
            "TOOL": str(tool),
            "SIGNLOG": str(log),
            "THUMB": THUMB,
            "CERT": "good",
            "SIG": "good",
        }
        e.update({"SIGN_EXIT": "0", "VERIFY_EXIT": "0", "F1": str(files[0]), "F2": str(files[1])})
        e.update(env)
        r = subprocess.run(
            [PS, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(script)],
            capture_output=True,
            text=True,
            env=e,
            timeout=60,
        )
        calls = log.read_text().splitlines() if log.exists() else []
        if log.exists():
            log.unlink()
        return r, calls

    go.tmp = tmp_path
    return go


PLAN = "$p = Get-SignPlan $env:THUMB $false '' '' $env:TOOL ''\n"
SIGN_BOTH = PLAN + "Invoke-Sign $p @($env:F1, $env:F2)"


def test_nothing_configured_means_no_plan(run):
    r, calls = run("if ($null -ne (Get-SignPlan '' $false '' '' '' '')) { throw 'a plan without a certificate' }")
    assert r.returncode == 0, r.stderr
    assert calls == []


def test_a_store_certificate_signs_with_sha256_and_an_rfc3161_timestamp_then_verifies(run):
    r, calls = run(SIGN_BOTH)
    assert r.returncode == 0, r.stderr + r.stdout
    assert len(calls) == 4, calls
    for i, f in enumerate(("heffy.exe", "heffy-cli.exe")):
        sign, verify = calls[2 * i], calls[2 * i + 1]
        assert sign.startswith("sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 ")
        assert f"/sha1 {THUMB} /s My " in sign and sign.rstrip().endswith(f)
        assert "/sm" not in sign
        assert verify.startswith("verify /pa ") and verify.rstrip().endswith(f)
    assert "signed heffy.exe" in r.stdout and "signed heffy-cli.exe" in r.stdout


def test_no_secret_can_reach_signtools_command_line(run):
    """No password, .pfx or key option exists: a token asks for its PIN itself."""
    r, calls = run(SIGN_BOTH)
    assert r.returncode == 0, r.stderr
    for c in calls:
        assert not re.search(r"(^|\s)/(p|f|csp|kc|ac)(\s|$)", c, re.I), c
    src = block()
    assert not re.search(r'"/(p|f|kc|csp)"', src), "a password or key-file option appeared in the signing block"
    assert "pfx" not in SCRIPT.read_text(encoding="utf-8").split("# >>> signing")[0].lower()


def test_the_machine_store_and_another_timestamp_server_are_passed_through(run):
    r, calls = run(
        "$p = Get-SignPlan $env:THUMB $true '' '' $env:TOOL 'https://ts.example.org/rfc3161'\nInvoke-Sign $p @($env:F1)"
    )
    assert r.returncode == 0, r.stderr
    assert "/tr https://ts.example.org/rfc3161 " in calls[0] and calls[0].count("/sm") == 1


@pytest.mark.parametrize(
    "cert, said",
    [
        ("none", "there is no certificate"),
        ("no-key", "has no private key on this PC"),
        ("not-code", "is not a code-signing certificate"),
        ("expired", "not today"),
    ],
)
def test_a_certificate_that_cannot_sign_stops_the_build_before_anything_runs(run, cert, said):
    r, calls = run(SIGN_BOTH, CERT=cert)
    assert r.returncode != 0 and said in r.stderr + r.stdout
    assert calls == []


@pytest.mark.parametrize(
    "env, said",
    [
        ({"SIGN_EXIT": "1"}, "signtool could not sign heffy.exe"),
        ({"VERIFY_EXIT": "1"}, "signtool verify /pa does not accept heffy.exe"),
        ({"SIG": "unsigned"}, "is not validly signed after signing"),
        ({"SIG": "no-timestamp"}, "was signed without a timestamp"),
        ({"SIG": "other"}, "not by " + THUMB),
    ],
)
def test_a_file_is_accepted_only_with_a_valid_timestamped_signature_by_the_planned_signer(run, env, said):
    r, _ = run(SIGN_BOTH, **env)
    assert r.returncode != 0
    assert said in r.stderr + r.stdout
    assert "signed heffy-cli.exe" not in r.stdout


def azure(tmp_path: Path, meta: dict) -> tuple[Path, Path]:
    dlib = tmp_path / "x64" / "Azure.CodeSigning.Dlib.dll"
    dlib.parent.mkdir(exist_ok=True)
    dlib.write_bytes(b"dlib")
    md = tmp_path / "metadata.json"
    md.write_text(json.dumps(meta))
    return dlib, md


GOOD_META = {
    "Endpoint": "https://eus.codesigning.azure.net",
    "CodeSigningAccountName": "heffy",
    "CertificateProfileName": "public",
}


def test_azure_artifact_signing_uses_the_dlib_and_the_metadata_file(run):
    dlib, md = azure(run.tmp, GOOD_META)
    r, calls = run(
        "$p = Get-SignPlan '' $false $env:DLIB $env:META $env:TOOL ''\n$p.What\nInvoke-Sign $p @($env:F1)",
        DLIB=str(dlib),
        META=str(md),
    )
    assert r.returncode == 0, r.stderr
    assert calls[0].startswith("sign /fd SHA256 /tr http://timestamp.acs.microsoft.com /td SHA256 ")
    assert f"/dlib {dlib} /dmdf {md} " in calls[0] and "/sha1" not in calls[0]
    assert "account heffy, profile public" in r.stdout


@pytest.mark.parametrize(
    "meta, dlib_name, said",
    [
        ({**GOOD_META, "ClientSecret": "s3cr3t-value"}, None, "may hold only"),
        ({k: v for k, v in GOOD_META.items() if k != "CertificateProfileName"}, None, "needs CertificateProfileName"),
        ({**GOOD_META, "Endpoint": "https://evil.example.com"}, None, "codesigning.azure.net"),
        (GOOD_META, "other.dll", "Azure.CodeSigning.Dlib.dll"),
    ],
)
def test_a_wrong_azure_setup_is_refused_and_no_secret_is_echoed(run, meta, dlib_name, said):
    dlib, md = azure(run.tmp, meta)
    if dlib_name:
        dlib = dlib.rename(dlib.with_name(dlib_name))
    r, calls = run("Get-SignPlan '' $false $env:DLIB $env:META $env:TOOL '' | Out-Null", DLIB=str(dlib), META=str(md))
    out = r.stderr + r.stdout
    assert r.returncode != 0 and said in out
    assert "s3cr3t-value" not in out
    assert calls == []


def test_both_kinds_half_of_azure_or_an_odd_timestamp_address_are_refused(run):
    dlib, md = azure(run.tmp, GOOD_META)
    cases = [
        ("Get-SignPlan $env:THUMB $false $env:DLIB $env:META $env:TOOL ''", "not both"),
        ("Get-SignPlan '' $false $env:DLIB '' $env:TOOL ''", "needs both"),
        ("Get-SignPlan $env:THUMB $false '' '' $env:TOOL 'http://ts.example.org/x y'", "plain http or https"),
        ("Get-SignPlan $env:THUMB $false '' '' 'C:\\nowhere\\signtool.exe' ''", "there is no signtool"),
    ]
    for body, said in cases:
        r, _ = run(body + " | Out-Null", DLIB=str(dlib), META=str(md))
        assert r.returncode != 0 and said in r.stderr + r.stdout, (body, r.stderr)


def test_the_build_signs_the_staged_exes_before_packing_and_the_msi_after():
    src = SCRIPT.read_text(encoding="utf-8")
    plan = src.index("$SignPlan = Get-SignPlan")
    out = src.index("Protect-OutDir $Out\n")
    cargo = src.index("$CargoMessages = @(cargo build")
    exes = src.index("Invoke-Sign $SignPlan @($Installed.Values")
    wix = src.index("& $Wix build")
    msi = src.index("Invoke-Sign $SignPlan @($Msi)")
    hashed = src.index("$Hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Msi)")
    assert plan < out < cargo < exes < wix < msi < hashed


def checkout(tmp_path: Path) -> Path:
    root = tmp_path / "checkout"
    script = root / "clients/windows/packaging/build-msi.ps1"
    script.parent.mkdir(parents=True)
    shutil.copyfile(SCRIPT, script)
    return root


BUILD = r"""
$ErrorActionPreference = 'Stop'
function cargo { $global:LASTEXITCODE = 0; [IO.File]::WriteAllText($env:CARGO_RAN, 'yes'); Get-Content -LiteralPath $env:CARGO_MESSAGES }
function Invoke-WebRequest { throw 'stopped before download' }
$script = Join-Path $env:CHECKOUT 'clients\windows\packaging\build-msi.ps1'
try { & $script -PythonSha256 ('0' * 64) @args_here } catch { Write-Host "STOP: $($_.Exception.Message)" }
"""


def build_until_download(tmp_path: Path, args: str):
    root = checkout(tmp_path)
    ran = tmp_path / "cargo-ran"
    r = subprocess.run(
        [PS, "-NoProfile", "-NonInteractive", "-Command", BUILD.replace("@args_here", args)],
        cwd=tmp_path,
        env={**os.environ, "CHECKOUT": str(root), "CARGO_MESSAGES": str(cargo_messages(root)), "CARGO_RAN": str(ran)},
        capture_output=True,
        text=True,
        timeout=60,
    )
    return r.stdout + r.stderr, ran.exists()


def test_an_unconfigured_build_runs_as_before_and_says_it_is_unsigned(tmp_path):
    out, cargo_ran = build_until_download(tmp_path, "")
    assert "signing: none" in out and "will be unsigned" in out
    assert "STOP: stopped before download" in out and cargo_ran


def test_a_broken_signing_setup_stops_the_build_before_cargo(tmp_path):
    out, cargo_ran = build_until_download(
        tmp_path, "-SignAzureDlib 'C:\\nowhere\\Azure.CodeSigning.Dlib.dll' -SignAzureMetadata 'C:\\nowhere\\m.json'"
    )
    assert "STOP: -SignAzureDlib must be the x64 Azure.CodeSigning.Dlib.dll" in out
    assert not cargo_ran
    assert not (tmp_path / "checkout/clients/windows/packaging/out").exists()
