"""The MSI uses pinned WiX packages and refreshes the tool on each build."""

import shutil
import subprocess
import sys
from pathlib import Path

import pytest


@pytest.mark.skipif(sys.platform != "win32" and not shutil.which("pwsh"), reason="needs PowerShell")
def test_wix_uses_only_pinned_packages_and_reinstalls_the_tool(tmp_path):
    script = Path(__file__).resolve().parents[1] / "clients/windows/packaging/build-msi.ps1"
    build = script.read_text(encoding="utf-8")
    # Run just the tool selection. The fake installer records the version
    # as plain text instead of downloading or executing any binaries.
    setup = build[build.index('Write-Host "4/4 MSI') : build.index("$Msi = ")]
    old = tmp_path / "tools/wix.exe"
    old.parent.mkdir()
    old.write_text("previous", encoding="ascii")
    command = (
        r"""
        $ErrorActionPreference = 'Stop'
        $Out = (Get-Location).Path
        $global:installed = @()
        $global:downloads = 0
        function Invoke-WebRequest($Uri, $OutFile, [switch]$UseBasicParsing) {
            $global:downloads++
            [IO.File]::WriteAllText($OutFile, 'fixture')
        }
        function Get-FileHash($Algorithm, $LiteralPath) {
            if ($Algorithm -ne 'SHA256' -or [IO.File]::ReadAllText($LiteralPath) -ne 'fixture') {
                throw 'unexpected hash input'
            }
            @{ Hash = $WixPins[$WixVersion][$Id] }
        }
        function dotnet {
            $dir = $args[$args.IndexOf('--tool-path') + 1]
            $version = $args[$args.IndexOf('--version') + 1]
            if (Test-Path -LiteralPath $dir) { throw 'stale tool directory' }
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
            if ($WixVersion -eq '5.0.3' -and $_.Exception.Message -like 'no SHA-256 pins for WiX 5.0.3*') {
                continue
            }
            throw
          }
            if ($WixVersion -eq '5.0.3') { throw 'unpinned version accepted' }
            if ([IO.File]::ReadAllText((Join-Path $Tools 'wix.exe')) -ne $WixVersion) {
                throw "wrong tool for WiX $WixVersion"
            }
        }
        if (($installed -join ',') -ne '5.0.2,5.0.2') { throw 'expected fresh tool each time' }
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
