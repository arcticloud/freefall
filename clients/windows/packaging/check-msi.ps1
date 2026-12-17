<#
.SYNOPSIS
  Install the built Freefall MSI, check what a user sees, then remove it.

.DESCRIPTION
  For a throwaway Windows machine (the msi CI job), run as administrator. It
  installs the MSI silently and checks:
  - Apps and features lists Freefall (an uninstall entry named Freefall, with
    its version, the uninstall command and the Drop icon);
  - the Start menu entry "Freefall" opens bin\freefall-app.exe;
  - the installed files are there, and the installed brain imports, with the
    parts of pywin32 that mcp uses and on-device speech (onnxruntime, onnx_asr,
    numpy, with the C++ runtime next to python.exe);
  - bin\ is on the machine PATH, and freefall-brain.cmd and freefall-windows.exe
    found by name there are the installed ones;
  - the installed app finds the bundled brain, starts it and connects to it
    (freefall-app --headless-test --fake: no windows, nothing captured, with
    its settings, keys folder and logs in a temporary APPDATA);
  - removing it while that app and its brain still run ends both, and takes
    away the entry, the Start menu entry, the folder, the PATH entry and the
    "Open Freefall when I sign in" value (set here as the app would).
  Both msiexec logs are written next to the MSI.

.EXAMPLE
  pwsh clients/windows/packaging/check-msi.ps1 -Msi clients/windows/packaging/out/Freefall-0.2.0-x64.msi
#>
param(
  [Parameter(Mandatory = $true)] [string] $Msi,
  # Default: the version in the file name build-msi.ps1 gives it.
  [string] $Version = ""
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Msi = (Resolve-Path -LiteralPath $Msi).Path
if (-not $Version) {
  if ((Split-Path -Leaf $Msi) -notmatch '^Freefall-(\d+\.\d+\.\d+)-x64\.msi$') { throw "pass -Version: no version in the file name $Msi" }
  $Version = $Matches[1]
}
$Logs = Split-Path -Parent $Msi
$InstallDir = Join-Path $env:ProgramFiles "Freefall"
$Shortcut = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\Freefall.lnk"
$UninstallKeys = @(
  "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*",
  "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
)
$RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"

function Get-AppsEntry {
  @(Get-ItemProperty -Path $UninstallKeys -ErrorAction SilentlyContinue |
    Where-Object { $_.PSObject.Properties["DisplayName"] -and $_.DisplayName -ceq "Freefall" })
}

function Invoke-Msiexec([string[]] $Arguments) {
  $p = Start-Process -FilePath "msiexec.exe" -ArgumentList $Arguments -Wait -PassThru
  # 3010: done, a restart is needed to finish; 1641: done, a restart was started.
  if ($p.ExitCode -notin @(0, 3010, 1641)) { throw "msiexec $($Arguments -join ' ') exited with $($p.ExitCode)" }
  $p.ExitCode
}

# Processes started from the install folder (the app, its brain's python.exe).
function Get-Installed {
  @(Get-CimInstance Win32_Process -Filter "Name = 'freefall-app.exe' OR Name = 'python.exe'" |
    Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($InstallDir + "\", [StringComparison]::OrdinalIgnoreCase) })
}

if (Get-AppsEntry) { throw "Freefall is already installed on this machine; this check needs a clean one" }
if (Get-ItemProperty -LiteralPath $RunKey -Name "Freefall" -ErrorAction SilentlyContinue) {
  throw "this user already has a Freefall sign-in entry; this check needs a clean one"
}

Write-Host "install"
[void] (Invoke-Msiexec @("/i", "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs 'install.log')`""))

$Entry = @(Get-AppsEntry)
if ($Entry.Count -ne 1) { throw "Apps and features: expected one Freefall entry, found $($Entry.Count)" }
$Entry = $Entry[0]
if ($Entry.DisplayVersion -ne $Version) { throw "Apps and features: version $($Entry.DisplayVersion), expected $Version" }
if ($Entry.Publisher -ne "Freefall") { throw "Apps and features: publisher '$($Entry.Publisher)'" }
if (-not ($Entry.UninstallString -match "MsiExec\.exe")) { throw "Apps and features: no uninstall command ($($Entry.UninstallString))" }
# ARPPRODUCTICON: Windows Installer keeps the icon in its cache and gives
# Apps and features its path as the product's ProductIcon.
$Installer = New-Object -ComObject WindowsInstaller.Installer
$IconPath = [string] $Installer.GetType().InvokeMember("ProductInfo", "GetProperty", $null, $Installer, @($Entry.PSChildName, "ProductIcon"))
if (-not $IconPath -or -not (Test-Path -LiteralPath $IconPath)) { throw "Apps and features: no icon ('$IconPath')" }
Write-Host "Apps and features: $($Entry.DisplayName) $($Entry.DisplayVersion), icon $IconPath"

foreach ($f in @("freefall-brain.cmd", "bin\freefall-brain.cmd", "bin\freefall-app.exe", "bin\freefall-windows.exe",
    "brain\python\python.exe", "brain\python\msvcp140.dll", "brain\python\msvcp140_1.dll", "LICENSE.txt")) {
  if (-not (Test-Path -LiteralPath (Join-Path $InstallDir $f))) { throw "missing after install: $f" }
}
if (Test-Path -LiteralPath (Join-Path $InstallDir "freefall.cmd")) { throw "the old prompt-loop launcher freefall.cmd is still installed" }

# What a user types in a new CMD window finds both commands on PATH (public
# #1105: freefall-brain.cmd was only in the install folder, not on PATH). A new
# terminal reads PATH from the registry; this process still has the old one.
# The installer adds bin\ to the machine PATH (System="yes"), and the
# uninstall takes it away again (public #1131).
function Get-MachinePathEntries {
  @(([Environment]::GetEnvironmentVariable("Path", "Machine") + "") -split ";" |
    Where-Object { $_ } | ForEach-Object { $_.TrimEnd("\") })
}
$BinDir = Join-Path $InstallDir "bin"
if ((Get-MachinePathEntries) -notcontains $BinDir) { throw "machine PATH is missing $BinDir" }
# cmd.exe and where.exe look in the current folder before PATH: run from one
# with no launcher in it, so only the installed copy can answer (public #1131).
Push-Location -LiteralPath $env:TEMP
$OldPath = $env:Path
$env:Path = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" + [Environment]::GetEnvironmentVariable("Path", "User")
try {
  foreach ($Name in @("freefall-brain.cmd", "freefall-windows.exe")) {
    $Found = @(& where.exe $Name 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $Found) { throw "$Name is not on PATH after install" }
    $Want = Join-Path $BinDir $Name
    if ($Found[0].Trim() -ne $Want) { throw "$Name resolves to '$($Found[0])', expected '$Want'" }
    Write-Host "on PATH: $Name -> $($Found[0])"
  }
  # By name, through the bin\ launcher, to the brain: it answers --help.
  $Help = & cmd.exe /d /c "freefall-brain.cmd --help" | Out-String
  if ($LASTEXITCODE -ne 0 -or $Help -notmatch "usage") { throw "freefall-brain.cmd --help by name failed: $Help" }
  Write-Host "freefall-brain.cmd by name: starts the brain"
} finally {
  $env:Path = $OldPath
  Pop-Location
}
# The launchers keep CRLF line ends (cmd can miss a goto label in LF-only files).
$Launcher = [IO.File]::ReadAllText((Join-Path $InstallDir "freefall-brain.cmd"))
if ($Launcher -match "[^\r]`n") { throw "freefall-brain.cmd was installed with LF-only line ends" }

if (-not (Test-Path -LiteralPath $Shortcut)) { throw "no Start menu entry at $Shortcut" }
$Link = (New-Object -ComObject WScript.Shell).CreateShortcut($Shortcut)
$Want = Join-Path $InstallDir "bin\freefall-app.exe"
if ($Link.TargetPath -ne $Want) { throw "the Start menu entry points at '$($Link.TargetPath)', expected '$Want'" }
Write-Host "Start menu: Freefall -> $($Link.TargetPath)"

$Python = Join-Path $InstallDir "brain\python\python.exe"
& $Python -I -B -c "import freefall.cli, pywintypes, win32api, win32con, win32job, mcp.os.win32.utilities; print('installed brain imports')"
if ($LASTEXITCODE -ne 0) { throw "the installed brain does not import" }
& $Python -I -B (Join-Path $PSScriptRoot "speech-check.py")
if ($LASTEXITCODE -ne 0) { throw "on-device speech does not load from the installed brain" }

# The installed app finds the bundled brain (bin\..\brain\python\python.exe),
# starts it and connects with its owner proof. A scripted model (fake:demo)
# needs no key; --fake: no screen capture, no input hooks, no windows. Its
# settings, history and logs go to a throwaway APPDATA and LOCALAPPDATA. The
# last step keeps it running for the uninstall below.
$AppHome = Join-Path ([IO.Path]::GetTempPath()) ("freefall-check-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path (Join-Path $AppHome "Roaming"), (Join-Path $AppHome "Local") | Out-Null
$Listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$Listener.Start()
$Port = $Listener.LocalEndpoint.Port
$Listener.Stop()
$Script = Join-Path $AppHome "script.json"
$Trace = Join-Path $AppHome "headless.jsonl"
@(
  @{ settings = @{ brain_url = "ws://127.0.0.1:$Port/v1/session"; provider = "fake:demo"; decider = "local"; stt = "" } },
  @{ action = @{ type = "accept_disclosure" } },
  @{ wait = @{ connected = $true; timeout = 120 } },
  @{ sleep = 600 }
) | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $Script -Encoding utf8
$SavedEnv = @{ APPDATA = $env:APPDATA; LOCALAPPDATA = $env:LOCALAPPDATA }
$env:APPDATA = Join-Path $AppHome "Roaming"
$env:LOCALAPPDATA = Join-Path $AppHome "Local"
try {
  $App = Start-Process -FilePath (Join-Path $InstallDir "bin\freefall-app.exe") -PassThru -WindowStyle Hidden `
    -ArgumentList @("--headless-test", "--fake", "--script", "`"$Script`"", "--out", "`"$Trace`"", "--timeout", "900")
} finally {
  $env:APPDATA = $SavedEnv.APPDATA
  $env:LOCALAPPDATA = $SavedEnv.LOCALAPPDATA
}
$Deadline = (Get-Date).AddSeconds(150)
$Connected = $false
while ((Get-Date) -lt $Deadline -and -not $App.HasExited) {
  if ((Test-Path -LiteralPath $Trace) -and (Select-String -LiteralPath $Trace -SimpleMatch '"n":4' -Quiet)) { $Connected = $true; break }
  Start-Sleep -Milliseconds 500
}
if (-not $Connected) {
  if (Test-Path -LiteralPath $Trace) { Get-Content -LiteralPath $Trace -Tail 20 | ForEach-Object { Write-Host "  $_" } }
  $BrainLog = Join-Path $AppHome "Local\Freefall\logs\brain.log"
  if (Test-Path -LiteralPath $BrainLog) { Get-Content -LiteralPath $BrainLog -Tail 20 | ForEach-Object { Write-Host "  brain: $_" } }
  if (-not $App.HasExited) { Stop-Process -Id $App.Id -Force }
  throw "the installed freefall-app did not start and connect to the bundled brain"
}
$Running = @(Get-Installed)
$Brain = @($Running | Where-Object { $_.Name -eq "python.exe" })
if ($Brain.Count -lt 1) { throw "the app connected, but no brain runs from $InstallDir" }
Write-Host "installed app: started the bundled brain ($($Brain[0].ExecutablePath)) on port $Port and connected"

# What the app writes when "Open Freefall when I sign in" is on.
New-ItemProperty -LiteralPath $RunKey -Name "Freefall" -PropertyType String -Value "`"$(Join-Path $InstallDir 'bin\freefall-app.exe')`"" -Force | Out-Null

Write-Host "uninstall, with the app and its brain running"
$Code = Invoke-Msiexec @("/x", "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs 'uninstall.log')`"")
if ($Code -ne 0) { throw "the uninstall needs a restart (exit $Code): something still held the installed files" }
if (-not $App.WaitForExit(10000)) { throw "the uninstall did not end freefall-app.exe" }
$Left = @(Get-CimInstance Win32_Process -Filter "Name = 'python.exe'" | Where-Object { $_.ProcessId -in @($Brain | ForEach-Object { $_.ProcessId }) })
if ($Left) { throw "the brain (python.exe $($Left[0].ProcessId)) still runs after the uninstall" }
Write-Host "the uninstall ended the app and its brain"
if (Get-AppsEntry) { throw "Apps and features still lists Freefall after uninstall" }
if (Test-Path -LiteralPath $Shortcut) { throw "the Start menu entry is still there after uninstall" }
if (Test-Path -LiteralPath $InstallDir) { throw "$InstallDir is still there after uninstall" }
if ((Get-MachinePathEntries) -contains $BinDir) { throw "machine PATH still has $BinDir after uninstall" }
if (Get-ItemProperty -LiteralPath $RunKey -Name "Freefall" -ErrorAction SilentlyContinue) {
  Remove-ItemProperty -LiteralPath $RunKey -Name "Freefall"
  throw "the Open Freefall when I sign in value is still there after uninstall"
}
Remove-Item -LiteralPath $AppHome -Recurse -Force -ErrorAction SilentlyContinue
Write-Host "install check: PASS"
