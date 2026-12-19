<#
.SYNOPSIS
  Install the built Heffy MSI, check what a user sees, then remove it.

.DESCRIPTION
  For a throwaway Windows machine (the msi CI job), run as administrator. It
  installs the MSI silently and checks:
  - Apps and features lists Heffy (an uninstall entry named Heffy, with
    its version, the uninstall command and the Drop icon);
  - the Start menu entry "Heffy", the desktop shortcut and the sign-in
    value written as the user (open by default) are there;
  - the installed files are there, and the installed brain imports, with the
    parts of pywin32 that mcp uses and on-device speech (onnxruntime, onnx_asr,
    numpy, with the C++ runtime next to python.exe);
  - bin\ is on the machine PATH, and heffy-brain.cmd and heffy-cli.exe
    found by name there are the installed ones;
  - no installed file outside the brain's Python packages is named after
    the upstream project, and the licences file Settings > About opens is there;
  - the installed app finds the bundled brain, starts it and connects to it
    (heffy --self-test: fixed steps, no windows, nothing captured, keys in
    memory, its settings and logs in a new folder under TEMP);
  - removing it while that app and its brain still run ends both, and takes
    away the entry, the Start menu entry, the desktop shortcut, the folder,
    the PATH entry, the saved installer choices and the "Open Heffy when I
    sign in" value (set here as the app would).
  Both msiexec logs are written next to the MSI.

.EXAMPLE
  pwsh clients/windows/packaging/check-msi.ps1 -Msi clients/windows/packaging/out/Heffy-0.2.0-x64.msi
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
  if ((Split-Path -Leaf $Msi) -notmatch '^Heffy-(\d+\.\d+\.\d+)-x64\.msi$') { throw "pass -Version: no version in the file name $Msi" }
  $Version = $Matches[1]
}
$Logs = Split-Path -Parent $Msi
$InstallDir = Join-Path $env:ProgramFiles "Heffy"
$Shortcut = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\Heffy.lnk"
$UninstallKeys = @(
  "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*",
  "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
)
$RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$MarkerKey = "HKCU:\Software\Heffy\Installer"

function Get-AppsEntry {
  @(Get-ItemProperty -Path $UninstallKeys -ErrorAction SilentlyContinue |
    Where-Object { $_.PSObject.Properties["DisplayName"] -and $_.DisplayName -ceq "Heffy" })
}

function Invoke-Msiexec([string[]] $Arguments) {
  $p = Start-Process -FilePath "msiexec.exe" -ArgumentList $Arguments -Wait -PassThru
  # 3010: done, a restart is needed to finish; 1641: done, a restart was started.
  if ($p.ExitCode -notin @(0, 3010, 1641)) { throw "msiexec $($Arguments -join ' ') exited with $($p.ExitCode)" }
  $p.ExitCode
}

# Processes started from the install folder (the app, its brain's python.exe).
function Get-Installed {
  @(Get-CimInstance Win32_Process -Filter "Name = 'heffy.exe' OR Name = 'python.exe'" |
    Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($InstallDir + "\", [StringComparison]::OrdinalIgnoreCase) })
}

if (Get-AppsEntry) { throw "Heffy is already installed on this machine; this check needs a clean one" }
if (Get-ItemProperty -LiteralPath $RunKey -Name "Heffy" -ErrorAction SilentlyContinue) {
  throw "this user already has a Heffy sign-in entry; this check needs a clean one"
}
if (Test-Path -LiteralPath $MarkerKey) {
  throw "this user already has saved Heffy installer choices; this check needs a clean one"
}

Write-Host "install"
[void] (Invoke-Msiexec @("/i", "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs 'install.log')`""))

$Entry = @(Get-AppsEntry)
if ($Entry.Count -ne 1) { throw "Apps and features: expected one Heffy entry, found $($Entry.Count)" }
$Entry = $Entry[0]
if ($Entry.DisplayVersion -ne $Version) { throw "Apps and features: version $($Entry.DisplayVersion), expected $Version" }
if ($Entry.Publisher -ne "Heffy") { throw "Apps and features: publisher '$($Entry.Publisher)'" }
if (-not ($Entry.UninstallString -match "MsiExec\.exe")) { throw "Apps and features: no uninstall command ($($Entry.UninstallString))" }
# ARPPRODUCTICON: Windows Installer keeps the icon in its cache and gives
# Apps and features its path as the product's ProductIcon.
$Installer = New-Object -ComObject WindowsInstaller.Installer
$IconPath = [string] $Installer.GetType().InvokeMember("ProductInfo", "GetProperty", $null, $Installer, @($Entry.PSChildName, "ProductIcon"))
if (-not $IconPath -or -not (Test-Path -LiteralPath $IconPath)) { throw "Apps and features: no icon ('$IconPath')" }
Write-Host "Apps and features: $($Entry.DisplayName) $($Entry.DisplayVersion), icon $IconPath"

foreach ($f in @("heffy-brain.cmd", "bin\heffy-brain.cmd", "bin\heffy.exe", "bin\heffy-cli.exe",
    "brain\python\python.exe", "brain\python\msvcp140.dll", "brain\python\msvcp140_1.dll", "brain\python\LICENSE.txt",
    "brain\runner\llama-server.exe", "brain\runner\llama.dll", "brain\runner\ggml-base.dll",
    "LICENSE.txt", "THIRD-PARTY-NOTICES.txt",
    "fonts\atkinson-hyperlegible\OFL.txt", "fonts\lexend\OFL.txt", "fonts\source-sans-3\OFL.txt",
    "fonts\atkinson-hyperlegible\AtkinsonHyperlegibleNext-wght.ttf", "fonts\lexend\Lexend-wght.ttf",
    "fonts\source-sans-3\SourceSans3-wght.ttf")) {
  if (-not (Test-Path -LiteralPath (Join-Path $InstallDir $f))) { throw "missing after install: $f" }
}
$OldBrand = "free" + "fall"
if (Test-Path -LiteralPath (Join-Path $InstallDir ($OldBrand + ".cmd"))) { throw "the old prompt-loop launcher $OldBrand.cmd is still installed" }
$SitePackages = Join-Path $InstallDir "brain\python\Lib\site-packages"
$OldNames = @(Get-ChildItem -LiteralPath $InstallDir -Recurse | Where-Object {
  $_.Name.IndexOf($OldBrand, [StringComparison]::OrdinalIgnoreCase) -ge 0 -and -not $_.FullName.StartsWith($SitePackages + "\", [StringComparison]::OrdinalIgnoreCase) })
if ($OldNames) { throw "installed under the old name: $(($OldNames | ForEach-Object { $_.FullName }) -join ', ')" }

# What a user types in a new CMD window finds both commands on PATH (public
# #1105: the brain launcher was only in the install folder, not on PATH). A new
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
  foreach ($Name in @("heffy-brain.cmd", "heffy-cli.exe")) {
    $Found = @(& where.exe $Name 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $Found) { throw "$Name is not on PATH after install" }
    $Want = Join-Path $BinDir $Name
    if ($Found[0].Trim() -ne $Want) { throw "$Name resolves to '$($Found[0])', expected '$Want'" }
    Write-Host "on PATH: $Name -> $($Found[0])"
  }
  # By name, through the bin\ launcher, to the brain: it answers --help.
  $Help = & cmd.exe /d /c "heffy-brain.cmd --help" | Out-String
  if ($LASTEXITCODE -ne 0 -or $Help -notmatch "usage") { throw "heffy-brain.cmd --help by name failed: $Help" }
  Write-Host "heffy-brain.cmd by name: starts the brain"
  # The installed heffy-cli.exe diagnostics export dispatches through the
  # bundled Python and keeps a relative --out in the folder it was started in
  # (not System32), across Windows startup hardening. This script runs as
  # administrator while the brain guard refuses elevated runs, so launch the
  # smoke check at medium integrity with an isolated profile and unique temp
  # folder, keeping the elevation guard in place.
  $DiagDir = Join-Path $env:TEMP ("heffy-cli-diag-" + [Guid]::NewGuid().ToString("N"))
  $DiagStart = Join-Path $DiagDir "start"
  $DiagHome = Join-Path $DiagDir "profile"
  $DiagLocal = Join-Path $DiagDir "local"
  $DiagRoaming = Join-Path $DiagDir "roaming"
  $DiagTemp = Join-Path $DiagDir "tmp"
  foreach ($DiagFolder in @($DiagStart, $DiagHome, $DiagLocal, $DiagRoaming, $DiagTemp)) {
    New-Item -ItemType Directory -Force -Path $DiagFolder | Out-Null
  }
  $DiagName = "heffy-cli-diag-check.zip"
  $DiagPath = Join-Path $DiagStart $DiagName
  $DiagScript = Join-Path $DiagDir "run.cmd"
  $DiagOut = Join-Path $DiagDir "output.txt"
  $DiagCode = Join-Path $DiagDir "exit.txt"
  $DiagLines = @(
    "@echo off",
    "set `"HOME=$DiagHome`"",
    "set `"USERPROFILE=$DiagHome`"",
    "set `"APPDATA=$DiagRoaming`"",
    "set `"LOCALAPPDATA=$DiagLocal`"",
    "set `"TEMP=$DiagTemp`"",
    "set `"TMP=$DiagTemp`"",
    "set `"XDG_DATA_HOME=$DiagLocal`"",
    "set `"XDG_CONFIG_HOME=$DiagRoaming`"",
    "cd /d `"$DiagStart`"",
    "where.exe heffy-cli.exe > `"$DiagOut`" 2>&1",
    "heffy-cli.exe diagnostics export --out $DiagName >> `"$DiagOut`" 2>&1",
    "echo %ERRORLEVEL%> `"$DiagCode`""
  )
  Set-Content -LiteralPath $DiagScript -Value $DiagLines -Encoding ASCII
  $RunAsCommand = "cmd.exe /d /c `"`"$DiagScript`"`""
  $RunAs = Start-Process -FilePath "runas.exe" -ArgumentList @("/trustlevel:0x20000", "`"$RunAsCommand`"") -Wait -PassThru -WindowStyle Hidden
  $DiagDeadline = (Get-Date).AddSeconds(120)
  while (-not (Test-Path -LiteralPath $DiagCode) -and (Get-Date) -lt $DiagDeadline) {
    Start-Sleep -Milliseconds 250
  }
  if (-not (Test-Path -LiteralPath $DiagCode)) {
    throw "heffy-cli.exe diagnostics export at medium integrity did not finish (runas exit $($RunAs.ExitCode))"
  }
  $DiagExit = (Get-Content -LiteralPath $DiagCode -Raw).Trim()
  $DiagOutput = if (Test-Path -LiteralPath $DiagOut) { Get-Content -LiteralPath $DiagOut -Raw } else { "" }
  if ($DiagExit -ne "0") { throw "heffy-cli.exe diagnostics export failed at medium integrity (exit $DiagExit): $DiagOutput" }
  if (-not (Test-Path -LiteralPath $DiagPath)) {
    throw "heffy-cli.exe diagnostics export did not write relative --out to $DiagPath (output: $DiagOutput)"
  }
  Remove-Item -LiteralPath $DiagDir -Recurse -Force -ErrorAction SilentlyContinue
  Write-Host "heffy-cli.exe diagnostics export: relative --out stays in the starting folder"
} finally {
  $env:Path = $OldPath
  Pop-Location
}
# The launchers keep CRLF line ends (cmd can miss a goto label in LF-only files).
$Launcher = [IO.File]::ReadAllText((Join-Path $InstallDir "heffy-brain.cmd"))
if ($Launcher -match "[^\r]`n") { throw "heffy-brain.cmd was installed with LF-only line ends" }

if (-not (Test-Path -LiteralPath $Shortcut)) { throw "no Start menu entry at $Shortcut" }
$Link = (New-Object -ComObject WScript.Shell).CreateShortcut($Shortcut)
$Want = Join-Path $InstallDir "bin\heffy.exe"
if ($Link.TargetPath -ne $Want) { throw "the Start menu entry points at '$($Link.TargetPath)', expected '$Want'" }
Write-Host "Start menu: Heffy -> $($Link.TargetPath)"

# The install default leaves the desktop shortcut and the sign-in value on;
# both are for this user, and the options are saved for the next upgrade.
$DesktopShortcut = @(
  (Join-Path ([Environment]::GetFolderPath("CommonDesktopDirectory")) "Heffy.lnk"),
  (Join-Path ([Environment]::GetFolderPath("DesktopDirectory")) "Heffy.lnk")
) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $DesktopShortcut) { throw "no Heffy desktop shortcut was installed" }
$DesktopLink = (New-Object -ComObject WScript.Shell).CreateShortcut($DesktopShortcut)
if ($DesktopLink.TargetPath -ne $Want) { throw "the desktop shortcut points at '$($DesktopLink.TargetPath)', expected '$Want'" }
Write-Host "Desktop: Heffy -> $($DesktopLink.TargetPath)"
$RunValue = (Get-ItemProperty -LiteralPath $RunKey -Name "Heffy" -ErrorAction SilentlyContinue).Heffy
$WantRun = "`"$Want`""
if ($RunValue -ne $WantRun) { throw "the installer's sign-in value is '$RunValue', expected '$WantRun'" }
$SavedOptions = Get-ItemProperty -LiteralPath $MarkerKey -ErrorAction SilentlyContinue
foreach ($Option in @("StartWithWindows", "DesktopShortcut", "StartMenuShortcut", "OpenAfterInstall")) {
  $Value = if ($SavedOptions) { $SavedOptions.PSObject.Properties[$Option].Value }
  if ($Value -ne "1") { throw "the installer did not save $Option as 1" }
}
Write-Host "installer options: sign-in and shortcuts on, saved for upgrades"

$Python = Join-Path $InstallDir "brain\python\python.exe"
& $Python -I -B -c "import heffy.cli, pywintypes, win32api, win32con, win32job, mcp.os.win32.utilities; print('installed brain imports')"
if ($LASTEXITCODE -ne 0) { throw "the installed brain does not import" }
& $Python -I -B (Join-Path $PSScriptRoot "speech-check.py")
if ($LASTEXITCODE -ne 0) { throw "on-device speech does not load from the installed brain" }

# The installed app finds the bundled brain (bin\..\brain\python\python.exe),
# starts it and connects with its owner proof: heffy --self-test, the one
# thing a release build runs without windows. Fixed steps with a scripted
# model (fake:demo, no key), the fake screen and input, keys in memory, and
# settings, History and logs in a new folder of its own under %TEMP% (the
# "start" line of the trace names it). Its last step keeps it running for
# the uninstall below.
$AppHome = Join-Path ([IO.Path]::GetTempPath()) ("heffy-check-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $AppHome | Out-Null
$Trace = Join-Path $AppHome "self-test.jsonl"
$App = Start-Process -FilePath (Join-Path $InstallDir "bin\heffy.exe") -PassThru -WindowStyle Hidden `
  -ArgumentList @("--self-test", "--out", "`"$Trace`"", "--timeout", "900")
$Deadline = (Get-Date).AddSeconds(150)
$Connected = $false
while ((Get-Date) -lt $Deadline -and -not $App.HasExited) {
  if ((Test-Path -LiteralPath $Trace) -and (Select-String -LiteralPath $Trace -SimpleMatch '"n":4' -Quiet)) { $Connected = $true; break }
  Start-Sleep -Milliseconds 500
}
$SelfTestHome = $null
$Port = $null
if (Test-Path -LiteralPath $Trace) {
  foreach ($Line in Get-Content -LiteralPath $Trace) {
    $Event = $Line | ConvertFrom-Json
    if ($Event.kind -eq "start" -and $Event.home) { $SelfTestHome = [string] $Event.home }
    if ($Event.kind -eq "step" -and $Event.n -eq 1) { $Port = ([uri] [string] $Event.step.settings.brain_url).Port }
  }
}
if (-not $Connected) {
  if (Test-Path -LiteralPath $Trace) { Get-Content -LiteralPath $Trace -Tail 20 | ForEach-Object { Write-Host "  $_" } }
  if ($SelfTestHome) {
    $BrainLog = Join-Path $SelfTestHome "Local\logs\brain.log"
    if (Test-Path -LiteralPath $BrainLog) { Get-Content -LiteralPath $BrainLog -Tail 20 | ForEach-Object { Write-Host "  brain: $_" } }
  }
  if (-not $App.HasExited) { Stop-Process -Id $App.Id -Force }
  throw "the installed heffy.exe did not start and connect to the bundled brain"
}
if (-not $SelfTestHome -or -not $SelfTestHome.StartsWith([IO.Path]::GetTempPath(), [StringComparison]::OrdinalIgnoreCase)) {
  throw "the self-test did not keep its files in a folder of its own under TEMP ('$SelfTestHome')"
}
$Running = @(Get-Installed)
$Brain = @($Running | Where-Object { $_.Name -eq "python.exe" })
if ($Brain.Count -lt 1) { throw "the app connected, but no brain runs from $InstallDir" }
Write-Host "installed app: started the bundled brain ($($Brain[0].ExecutablePath)) on port $Port and connected"

# What the app writes when "Open Heffy when I sign in" is on.
New-ItemProperty -LiteralPath $RunKey -Name "Heffy" -PropertyType String -Value "`"$(Join-Path $InstallDir 'bin\heffy.exe')`"" -Force | Out-Null

Write-Host "uninstall, with the app and its brain running"
$Code = Invoke-Msiexec @("/x", "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs 'uninstall.log')`"")
if ($Code -ne 0) { throw "the uninstall needs a restart (exit $Code): something still held the installed files" }
if (-not $App.WaitForExit(10000)) { throw "the uninstall did not end heffy.exe" }
$Left = @(Get-CimInstance Win32_Process -Filter "Name = 'python.exe'" | Where-Object { $_.ProcessId -in @($Brain | ForEach-Object { $_.ProcessId }) })
if ($Left) { throw "the brain (python.exe $($Left[0].ProcessId)) still runs after the uninstall" }
Write-Host "the uninstall ended the app and its brain"
if (Get-AppsEntry) { throw "Apps and features still lists Heffy after uninstall" }
if (Test-Path -LiteralPath $Shortcut) { throw "the Start menu entry is still there after uninstall" }
if ($DesktopShortcut -and (Test-Path -LiteralPath $DesktopShortcut)) { throw "the desktop shortcut is still there after uninstall" }
if (Test-Path -LiteralPath $MarkerKey) { throw "the saved installer choices are still there after uninstall" }
if (Test-Path -LiteralPath $InstallDir) { throw "$InstallDir is still there after uninstall" }
if ((Get-MachinePathEntries) -contains $BinDir) { throw "machine PATH still has $BinDir after uninstall" }
if (Get-ItemProperty -LiteralPath $RunKey -Name "Heffy" -ErrorAction SilentlyContinue) {
  Remove-ItemProperty -LiteralPath $RunKey -Name "Heffy"
  throw "the Open Heffy when I sign in value is still there after uninstall"
}
Remove-Item -LiteralPath $AppHome -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $SelfTestHome -Recurse -Force -ErrorAction SilentlyContinue
Write-Host "install check: PASS"
