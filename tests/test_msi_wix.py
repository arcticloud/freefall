"""The MSI uses pinned WiX packages and refreshes the tool on each build."""

import hashlib
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest


SCRIPT = Path(__file__).resolve().parents[1] / "clients/windows/packaging/build-msi.ps1"


def test_only_verified_bytes_feed_an_isolated_tool_restore():
    build = SCRIPT.read_text(encoding="utf-8")
    setup = build[build.index("$WixPins = ") : build.index("$Msi = ")]
    assert setup.index("if (-not $WixPins.ContainsKey") < setup.index("Invoke-WebRequest")
    assert setup.index("if ($Got -ne $Pin)") < setup.index("$Packages[$Id] = $File")
    assert setup.index("$Packages[$Id] = $File") < setup.index("dotnet tool install")
    assert "$env:NUGET_PACKAGES = Join-Path" in setup
    assert "$env:NUGET_PACKAGES = $PreviousNuGetPackages" in setup
    assert "--no-cache" in setup
    assert "<fallbackPackageFolders><clear />" in setup


@pytest.mark.skipif(sys.platform != "win32" and not shutil.which("pwsh"), reason="needs PowerShell")
def test_wix_cache_follows_the_requested_version(tmp_path):
    build = SCRIPT.read_text(encoding="utf-8")
    # Run just the tool selection. The fake installer records the version
    # as plain text instead of downloading or executing any binaries.
    setup = build[build.index('Write-Host "4/4 MSI') : build.index("$Msi = ")]
    # Supply local stand-ins for all three packages. Hash verification
    # still runs. Exercise the script's refusal of an unpinned version too.
    pin = hashlib.sha256(b"fixture").hexdigest().upper()
    setup, count = re.subn(r'"[0-9A-F]{64}"', f'"{pin}"', setup)
    assert count == 3
    old = tmp_path / "tools/wix.exe"
    old.parent.mkdir()
    old.write_text("previous", encoding="ascii")
    command = (
        r"""
        $ErrorActionPreference = 'Stop'
        $Out = (Get-Location).Path
        $global:installed = @()
        $global:downloads = 0
        function Invoke-WebRequest {
            param($Uri, $OutFile, [switch]$UseBasicParsing)
            $global:downloads++
            [IO.File]::WriteAllText($OutFile, 'fixture', [Text.Encoding]::ASCII)
        }
        function dotnet {
            $dir = $args[$args.IndexOf('--tool-path') + 1]
            $version = $args[$args.IndexOf('--version') + 1]
            $global:installed += $version
            [IO.Directory]::CreateDirectory($dir) | Out-Null
            [IO.File]::WriteAllText((Join-Path $dir 'wix.exe'), $version)
            $global:LASTEXITCODE = 0
        }
        foreach ($WixVersion in '5.0.2', '5.0.3', '5.0.2') {
          try {
        """
        + setup
        + r"""
          } catch {
              if ($WixVersion -eq '5.0.3' -and $_.Exception.Message.StartsWith('no SHA-256 pins')) { continue }
              throw
          }
            if ($WixVersion -ne '5.0.2') { throw 'unpinned tool accepted' }
            if ([IO.File]::ReadAllText((Join-Path $Tools 'wix.exe')) -ne $WixVersion) {
                throw "wrong tool for WiX $WixVersion"
            }
        }
        if (($installed -join ',') -ne '5.0.2,5.0.2') { throw 'expected a fresh install per build' }
        if ($downloads -ne 3) { throw 'expected only the three pinned packages' }
        """
    )
    subprocess.run(
        [shutil.which("pwsh") or "powershell.exe", "-NoProfile", "-NonInteractive", "-Command", command],
        cwd=tmp_path,
        check=True,
        timeout=30,
    )
    assert old.read_text(encoding="ascii") == "previous"
