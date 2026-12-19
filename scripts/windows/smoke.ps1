<#
.SYNOPSIS
  Smoke check for a Heffy install on a clean Windows 11 test stand.

.DESCRIPTION
  Checks the installed version in Apps and features, starts heffy.exe from the
  install folder, requires heffy-cli doctor to exit 0, checks the log folder
  and confirms the current run has no ERROR lines. With -Uninstall it then
  removes Heffy and checks that no install files, shortcuts, PATH entry, sign
  in value or saved installer choices remain. It never reads API keys and it
  never uses the network except for the GitHub release download with
  -Download. Use -DryRun to print the steps only.

.PARAMETER DryRun
  Print the steps and exit 0 without touching the machine.

.PARAMETER Download
  Download the latest release MSI and SHA256SUMS from GitHub, verify the hash
  and install the MSI when Heffy is not installed yet.

.PARAMETER Uninstall
  Uninstall Heffy after the checks and confirm the install is gone.

.PARAMETER ExpectedVersion
  Optional exact version to require, for example 0.2.5.
#>
param(
  [switch] $DryRun,
  [switch] $Download,
  [switch] $Uninstall,
  [string] $ExpectedVersion = ""
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
Set-StrictMode -Version Latest

# Print the planned steps in dry-run mode and exit before touching Windows.
if ($DryRun) {
  Write-Host "Heffy Windows smoke test (dry run)"
  foreach ($step in @(
      "download the latest release MSI and SHA256SUMS from GitHub when -Download is given",
      "find the single Heffy entry and installed version in Apps and features",
      "start heffy.exe from the install folder and confirm the process is running",
      "run heffy-cli doctor and require exit code 0",
      "check the log folder and confirm the current run has no ERROR lines",
      "uninstall Heffy with -Uninstall and confirm no install files or shortcuts remain"
    )) {
    Write-Host "Would $step"
  }
  exit 0
}

# Stop with a clear reason when a check fails.
function Fail([string] $Message) {
  Write-Host "FAIL: $Message"
  exit 1
}

# Run msiexec and accept success, restart needed and restart started exit codes.
function Invoke-Msiexec([string[]] $Arguments) {
  $process = Start-Process -FilePath "msiexec.exe" -ArgumentList $Arguments -Wait -PassThru
  if ($process.ExitCode -notin @(0, 3010, 1641)) {
    Fail "msiexec $($Arguments -join ' ') exited with $($process.ExitCode)"
  }
  return $process.ExitCode
}

# Find every Heffy entry in Apps and features.
function Get-AppsEntry {
  $keys = @(
    "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*",
    "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
  )
  return @(Get-ItemProperty -Path $keys -ErrorAction SilentlyContinue |
      Where-Object { $_.PSObject.Properties["DisplayName"] -and $_.DisplayName -ceq "Heffy" })
}

# Find processes that run from the installed Heffy folder.
function Get-InstalledProcesses {
  return @(Get-CimInstance Win32_Process -Filter "Name = 'heffy.exe' OR Name = 'python.exe'" |
      Where-Object {
        $_.ExecutablePath -and $_.ExecutablePath.StartsWith($InstallDir + "\", [StringComparison]::OrdinalIgnoreCase)
      })
}

# Work out every path from the environment so any user and drive works.
$InstallDir = Join-Path $env:ProgramFiles "Heffy"
$BinDir = Join-Path $InstallDir "bin"
$HeffyExe = Join-Path $BinDir "heffy.exe"
$HeffyCli = Join-Path $BinDir "heffy-cli.exe"
$LogDir = Join-Path $env:LOCALAPPDATA "Heffy\logs"
$StartMenuShortcut = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\Heffy.lnk"
$DesktopShortcuts = @(
  (Join-Path ([Environment]::GetFolderPath("CommonDesktopDirectory")) "Heffy.lnk"),
  (Join-Path ([Environment]::GetFolderPath("DesktopDirectory")) "Heffy.lnk")
)
$RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$MarkerKey = "HKCU:\Software\Heffy\Installer"
$DownloadDir = $null

# Download the latest release installer and checksum, verify the hash and install if needed.
if ($Download) {
  Write-Host "Downloading the latest release from GitHub"
  $DownloadDir = Join-Path ([IO.Path]::GetTempPath()) ("heffy-smoke-" + [Guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Force -Path $DownloadDir | Out-Null
  $base = "https://github.com/arcticloud/heffy/releases/latest/download"
  $msi = Join-Path $DownloadDir "Heffy-windows-x64.msi"
  $sums = Join-Path $DownloadDir "SHA256SUMS"
  Invoke-WebRequest -Uri "$base/Heffy-windows-x64.msi" -OutFile $msi
  Invoke-WebRequest -Uri "$base/SHA256SUMS" -OutFile $sums
  $sumLines = @(Get-Content -LiteralPath $sums | Where-Object { $_ -match '^\s*[0-9A-Fa-f]{64}\s+\*?Heffy-windows-x64\.msi\s*$' })
  if ($sumLines.Count -ne 1) { Fail "SHA256SUMS does not list Heffy-windows-x64.msi exactly once" }
  $wantHash = ([regex]::Match($sumLines[0], '[0-9A-Fa-f]{64}')).Value.ToUpperInvariant()
  $gotHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $msi).Hash.ToUpperInvariant()
  if ($gotHash -ne $wantHash) { Fail "downloaded MSI hash $gotHash does not match $wantHash" }
  Write-Host "Downloaded $msi and checked SHA-256 $gotHash"
  $foundBefore = @(Get-AppsEntry)
  if ($foundBefore.Count -eq 0) {
    $installLog = Join-Path $DownloadDir "install.log"
    Write-Host "Installing the downloaded MSI"
    [void] (Invoke-Msiexec @("/i", "`"$msi`"", "/qn", "/norestart", "/l*v", "`"$installLog`""))
  } elseif ($foundBefore.Count -eq 1) {
    Write-Host "Heffy is already installed, so the downloaded MSI was verified only"
  } else {
    Fail "Apps and features has $($foundBefore.Count) Heffy entries"
  }
}

# Check that one Heffy entry exists and print its installed version.
$entries = @(Get-AppsEntry)
if ($entries.Count -ne 1) { Fail "expected one Heffy entry in Apps and features, found $($entries.Count)" }
$entry = $entries[0]
$version = ""
if ($entry.PSObject.Properties["DisplayVersion"]) { $version = [string] $entry.DisplayVersion }
if (-not $version) { Fail "the Heffy entry in Apps and features has no version" }
if ($ExpectedVersion -and $version -ne $ExpectedVersion) { Fail "installed version is $version, expected $ExpectedVersion" }
if (-not (Test-Path -LiteralPath $HeffyExe)) { Fail "missing $HeffyExe" }
if (-not (Test-Path -LiteralPath $HeffyCli)) { Fail "missing $HeffyCli" }
Write-Host "Heffy installed version: $version"

# Check that the install bin folder is on the machine PATH.
$machinePath = @((([Environment]::GetEnvironmentVariable("Path", "Machine") + "") -split ";") |
    Where-Object { $_ } | ForEach-Object { $_.TrimEnd("\") })
if ($machinePath -notcontains $BinDir) { Fail "machine PATH is missing $BinDir" }
Write-Host "Machine PATH has $BinDir"

# Record existing log sizes before starting the app so only this run is checked.
$logSnapshot = @{}
if (Test-Path -LiteralPath $LogDir) {
  foreach ($file in @(Get-ChildItem -LiteralPath $LogDir -Filter "*.log" -File)) {
    $logSnapshot[$file.FullName] = $file.Length
  }
}

# Start heffy.exe from this install when it is not running yet and wait for the process.
$apps = @(Get-InstalledProcesses | Where-Object { $_.Name -eq "heffy.exe" })
if ($apps.Count -eq 0) {
  Write-Host "Starting $HeffyExe"
  [void] (Start-Process -FilePath $HeffyExe)
  $deadline = (Get-Date).AddSeconds(60)
  while ((Get-Date) -lt $deadline) {
    $apps = @(Get-InstalledProcesses | Where-Object { $_.Name -eq "heffy.exe" })
    if ($apps.Count -gt 0) { break }
    Start-Sleep -Milliseconds 500
  }
}
if ($apps.Count -eq 0) { Fail "heffy.exe did not start from $InstallDir" }
Write-Host "Heffy process is running: PID $($apps[0].ProcessId), $($apps[0].ExecutablePath)"

# Run heffy-cli doctor until it exits 0 or the wait runs out.
$doctorExit = 1
$doctorOutput = ""
$deadline = (Get-Date).AddSeconds(90)
while ((Get-Date) -lt $deadline) {
  $doctorOutput = (& $HeffyCli doctor 2>&1 | Out-String)
  $doctorExit = $LASTEXITCODE
  if ($doctorExit -eq 0) { break }
  Start-Sleep -Seconds 2
}
if ($doctorExit -ne 0) {
  Write-Host $doctorOutput
  Fail "heffy-cli doctor exited with $doctorExit"
}
Write-Host "heffy-cli doctor exited 0"

# Check the log folder exists and only the lines written in this run have no ERROR.
if (-not (Test-Path -LiteralPath $LogDir)) { Fail "log folder not found: $LogDir" }
$logFiles = @(Get-ChildItem -LiteralPath $LogDir -Filter "*.log" -File)
if ($logFiles.Count -eq 0) { Fail "no log files in $LogDir" }
$errors = @()
foreach ($file in $logFiles) {
  $bytes = [IO.File]::ReadAllBytes($file.FullName)
  $start = 0
  if ($logSnapshot.ContainsKey($file.FullName)) { $start = [int64] $logSnapshot[$file.FullName] }
  if ($bytes.Length -lt $start) { $start = 0 }
  if ($bytes.Length -eq $start) { continue }
  $text = [Text.Encoding]::UTF8.GetString($bytes, [int] $start, [int] ($bytes.Length - $start))
  foreach ($line in ($text -split "`r?`n")) {
    if ($line -cmatch '\bERROR\b') { $errors += "$($file.Name): $line" }
  }
}
if ($errors.Count -gt 0) { Fail "ERROR in this run's logs:`n$($errors -join "`n")" }
Write-Host "Log folder has no ERROR lines from this run: $LogDir"

# Uninstall when asked and confirm the install files and settings are gone.
if ($Uninstall) {
  Write-Host "Uninstalling Heffy"
  $productCode = [string] $entry.PSChildName
  if (-not $productCode) { Fail "cannot find the Heffy product code for uninstall" }
  $uninstallLog = Join-Path ([IO.Path]::GetTempPath()) ("heffy-smoke-uninstall-" + [Guid]::NewGuid().ToString("N") + ".log")
  $uninstallCode = Invoke-Msiexec @("/x", "`"$productCode`"", "/qn", "/norestart", "/l*v", "`"$uninstallLog`"")
  if ($uninstallCode -ne 0) { Fail "uninstall needs a restart (exit $uninstallCode); files may remain" }
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $deadline) {
    $left = @(Get-InstalledProcesses)
    if ($left.Count -eq 0) { break }
    Start-Sleep -Milliseconds 500
  }
  $left = @(Get-InstalledProcesses)
  if ($left.Count -gt 0) { Fail "a Heffy process still runs after uninstall" }
  if (@(Get-AppsEntry).Count -gt 0) { Fail "Apps and features still lists Heffy after uninstall" }
  if (Test-Path -LiteralPath $InstallDir) { Fail "$InstallDir is still there after uninstall" }
  if (Test-Path -LiteralPath $StartMenuShortcut) { Fail "Start menu shortcut is still there after uninstall" }
  foreach ($shortcut in $DesktopShortcuts) {
    if (Test-Path -LiteralPath $shortcut) { Fail "desktop shortcut $shortcut is still there after uninstall" }
  }
  if (Test-Path -LiteralPath $MarkerKey) { Fail "saved installer choices are still there after uninstall" }
  if (Get-ItemProperty -LiteralPath $RunKey -Name "Heffy" -ErrorAction SilentlyContinue) {
    Fail "the Open Heffy when I sign in value is still there after uninstall"
  }
  $machinePathAfter = @((([Environment]::GetEnvironmentVariable("Path", "Machine") + "") -split ";") |
      Where-Object { $_ } | ForEach-Object { $_.TrimEnd("\") })
  if ($machinePathAfter -contains $BinDir) { Fail "machine PATH still has $BinDir after uninstall" }
  Write-Host "Uninstall check: PASS"
}

# Remove the temporary download folder when this run created one.
if ($DownloadDir -and (Test-Path -LiteralPath $DownloadDir)) {
  Remove-Item -LiteralPath $DownloadDir -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "Windows smoke check: PASS"
exit 0
