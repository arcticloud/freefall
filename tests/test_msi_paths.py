"""Exercise the MSI staging step without a toolchain or downloads."""

import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path("clients/windows/packaging/build-msi.ps1")


@pytest.mark.skipif(sys.platform != "win32" and not shutil.which("pwsh"), reason="needs PowerShell")
@pytest.mark.parametrize("checkout", ["plain", "build[2026]"])
def test_msi_uses_literal_checkout_paths(tmp_path, checkout):
    root = tmp_path / checkout
    script = root / SCRIPT
    script.parent.mkdir(parents=True)
    shutil.copyfile(Path(__file__).resolve().parents[1] / SCRIPT, script)
    exe = root / "clients/target/release/freefall-windows.exe"
    exe.parent.mkdir(parents=True)
    exe.write_bytes(b"fixture")
    for name in ["heffy.exe", "freefall.ico", "freefall-app.res"]:
        (exe.parent / name).write_bytes(b"fixture")
    stage = script.parent / "out/stage"
    stage.mkdir(parents=True)
    stale = stage / "stale.txt"
    stale.touch()

    command = r"""
    $ErrorActionPreference = 'Stop'
    function cargo {
        $global:LASTEXITCODE = 0
        $exe = Join-Path $env:CHECKOUT 'clients\target\release\freefall-windows.exe'
        $dir = Split-Path -Parent $exe
        foreach ($name in 'freefall-windows', 'heffy') {
            @{ reason = 'compiler-artifact'; target = @{ name = $name; kind = @('bin') };
               package_id = $name; executable = Join-Path $dir "$name.exe" } | ConvertTo-Json -Compress
        }
        @{ reason = 'build-script-executed'; package_id = 'heffy'; out_dir = $dir } | ConvertTo-Json -Compress
    }
    function Invoke-WebRequest { throw 'stopped before download' }
    try {
        $script = Join-Path $env:CHECKOUT 'clients\windows\packaging\build-msi.ps1'
        # Give the throwaway output folder the same private ACL as a fresh build.
        $out = Join-Path $env:CHECKOUT 'clients\windows\packaging\out'
        $me = [Security.Principal.WindowsIdentity]::GetCurrent().User
        $acl = [Security.AccessControl.DirectorySecurity]::new()
        $acl.SetAccessRuleProtection($true, $false)
        $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
            $me, "FullControl", "ContainerInherit, ObjectInherit", "None", "Allow"))
        Set-Acl -LiteralPath $out -AclObject $acl
        & $script -PythonSha256 ('0' * 64)
    } catch {
        if ($_.Exception.Message -ne 'stopped before download') { throw }
        exit 0
    }
    exit 1
    """
    subprocess.run(
        [shutil.which("pwsh") or "powershell.exe", "-NoProfile", "-NonInteractive", "-Command", command],
        cwd=tmp_path,
        env={**os.environ, "CHECKOUT": str(root)},
        check=True,
        timeout=30,
    )
    assert not stale.exists()
    assert (stage / "bin" / exe.name).read_bytes() == b"fixture"
    assert (stage / "bin" / "heffy.exe").read_bytes() == b"fixture"
