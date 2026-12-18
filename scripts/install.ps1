# Install Heffy on Windows from the latest GitHub release.
#
#   irm https://raw.githubusercontent.com/arcticloud/heffy/main/scripts/install.ps1 | iex
#
# What it does, and nothing else:
#   1. downloads Heffy-windows-x64.msi and SHA256SUMS from the release
#      (the latest one, or the tag in $env:HEFFY_VERSION, e.g. v0.2.0);
#   2. checks the installer's SHA-256 against its one line in SHA256SUMS and
#      stops, deleting the download, when they differ or the line is missing;
#   3. keeps the checked file locked against changes and runs the normal
#      Windows Installer on it (msiexec from System32), which shows its own
#      window and asks for administrator rights (UAC) once;
#   4. prints the next step.
# It runs no other downloaded code, changes no proxy or security setting, and
# installs nothing when anything above fails. Works in Windows PowerShell 5.1
# and PowerShell 7.

$HeffyRepo = 'https://github.com/arcticloud/heffy'
$HeffyAsset = 'Heffy-windows-x64.msi'
$HeffySums = 'SHA256SUMS'

function Get-HeffyReleaseUrl {
    param([string] $Version)
    if (-not $Version) { return "$HeffyRepo/releases/latest/download" }
    if ($Version -notmatch '^v?[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.]+)?$') {
        throw "HEFFY_VERSION '$Version' is not a release tag like v0.2.0."
    }
    if (-not $Version.StartsWith('v')) { $Version = "v$Version" }
    return "$HeffyRepo/releases/download/$Version"
}

function Test-HeffySource {
    # Only GitHub over HTTPS, or a test server on this computer.
    param([string] $BaseUrl)
    $uri = [Uri] $BaseUrl
    if ($uri.Scheme -eq 'https' -and $uri.Host -eq 'github.com') { return }
    if ($uri.Scheme -eq 'http' -and $uri.Host -eq '127.0.0.1') { return }
    throw "Refusing to download Heffy from $BaseUrl."
}

function Get-HeffyExpectedHash {
    # The one SHA-256 that SHA256SUMS gives for $Name (sha256sum format:
    # "<64 hex>  <name>" or "<64 hex> *<name>"). Throws when it is missing,
    # malformed or listed more than once.
    param([string] $SumsPath, [string] $Name)
    $pattern = '^([0-9a-fA-F]{64}) [ *]' + [regex]::Escape($Name) + '$'
    $found = @(foreach ($line in [IO.File]::ReadAllLines($SumsPath)) {
        $trimmed = $line.TrimEnd("`r")
        if ($trimmed -cmatch $pattern) { $Matches[1].ToUpperInvariant() }
    })
    if ($found.Count -ne 1) {
        throw "$HeffySums from the release does not list $Name exactly once, so the download cannot be checked. Nothing was installed."
    }
    return $found[0]
}

function Get-HeffyDownload {
    param([string] $Url, [string] $OutFile)
    try {
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $OutFile
    } catch {
        $status = $null
        if ($_.Exception.Response) { $status = [int] $_.Exception.Response.StatusCode }
        if ($status -eq 404) {
            throw "There is no published Heffy release with $([IO.Path]::GetFileName($OutFile)) at $Url yet. See $HeffyRepo/releases."
        }
        throw "Could not download $Url ($($_.Exception.Message))."
    }
}

function Open-HeffyVerifiedInstaller {
    # Download the installer and SHA256SUMS into $Stage, then open the
    # installer so nobody can change or replace it, hash that open file and
    # compare. Returns the open stream (close it after the install) or throws.
    param([string] $BaseUrl, [string] $Stage)
    Test-HeffySource $BaseUrl
    $msi = Join-Path $Stage $HeffyAsset
    $sums = Join-Path $Stage $HeffySums
    Write-Host "Downloading $HeffyAsset from $BaseUrl ..."
    Get-HeffyDownload "$BaseUrl/$HeffySums" $sums
    Get-HeffyDownload "$BaseUrl/$HeffyAsset" $msi
    $expected = Get-HeffyExpectedHash $sums $HeffyAsset
    # FileShare.Read: Windows Installer may read it; nothing may write, rename or delete it.
    $stream = [IO.File]::Open($msi, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        $sha = [Security.Cryptography.SHA256]::Create()
        try { $actual = -join ($sha.ComputeHash($stream) | ForEach-Object { $_.ToString('X2') }) } finally { $sha.Dispose() }
    } catch {
        $stream.Dispose()
        throw
    }
    if ($actual -ne $expected) {
        $stream.Dispose()
        Remove-Item -LiteralPath $msi -Force -ErrorAction SilentlyContinue
        throw "The downloaded $HeffyAsset does not match $HeffySums (expected $expected, got $actual). It was deleted and nothing was installed."
    }
    Write-Host "Checked: the SHA-256 of $HeffyAsset matches $HeffySums."
    return $stream
}

function Invoke-HeffyMsi {
    # The normal Windows Installer, from System32 (not whatever msiexec PATH finds).
    param([string] $Msi)
    $msiexec = Join-Path ([Environment]::SystemDirectory) 'msiexec.exe'
    $p = Start-Process -FilePath $msiexec -ArgumentList @('/i', "`"$Msi`"") -Wait -PassThru
    return $p.ExitCode
}

function Get-HeffyInstallDir {
    $root = $env:ProgramW6432
    if (-not $root) { $root = $env:ProgramFiles }
    return Join-Path $root 'Heffy'
}

function Install-Heffy {
    param([string] $BaseUrl = (Get-HeffyReleaseUrl $env:HEFFY_VERSION))
    # Set here, not at the top: `irm | iex` runs this file in the caller's own
    # session, whose preferences stay as they were.
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'Heffy installs on Windows only.' }
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'Heffy needs 64-bit Windows 10 or 11.' }
    $stage = Join-Path ([IO.Path]::GetTempPath()) ('heffy-install-' + [Guid]::NewGuid().ToString('N'))
    [void] [IO.Directory]::CreateDirectory($stage)
    try {
        $stream = Open-HeffyVerifiedInstaller $BaseUrl $stage
        try {
            Write-Host 'Starting the Heffy installer. Windows will ask for administrator rights once.'
            $code = Invoke-HeffyMsi (Join-Path $stage $HeffyAsset)
        } finally {
            $stream.Dispose()
        }
    } finally {
        Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
    }
    switch ($code) {
        0 { }
        3010 { Write-Host 'Windows asks for a restart to finish the installation.' }
        1602 { throw 'The installer was cancelled. Nothing was installed.' }
        1223 { throw 'Administrator rights were not given, so nothing was installed.' }
        1618 { throw 'Another installation is running. Wait until it finishes, then run this again.' }
        default { throw "The Heffy installer stopped with code $code. Nothing new was installed." }
    }
    $cli = Join-Path (Get-HeffyInstallDir) 'bin\heffy-cli.exe'
    Write-Host ''
    Write-Host 'Heffy is installed. Open Heffy from the Start menu, pick a model, paste its key and agree to what it shares.'
    Write-Host 'Then check that it is ready. In a new terminal you can type just heffy-cli instead of the full path.'
    Write-Host "  & `"$cli`" doctor"
    Write-Host 'To let a coding agent use Heffy, print its MCP entry:'
    Write-Host "  & `"$cli`" mcp --print-config --client claude   # or codex, cursor, opencode"
}

Install-Heffy
