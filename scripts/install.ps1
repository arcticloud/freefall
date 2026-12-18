# Install Heffy on Windows from the latest GitHub release.
#
#   irm https://raw.githubusercontent.com/arcticloud/heffy/main/scripts/install.ps1 | iex
#
# What it does, and nothing else:
#   1. reads SHA256SUMS from the release (the latest one, or the tag in
#      $env:HEFFY_VERSION, e.g. v0.2.0) into memory and takes the one line
#      for Heffy-windows-x64.msi;
#   2. downloads the installer into a new folder only this user, SYSTEM and
#      Administrators may open. Every redirect is checked before it is
#      followed: only HTTPS to github.com, objects.githubusercontent.com or
#      release-assets.githubusercontent.com;
#   3. keeps the installer open from the moment it is written, so nothing can
#      change, delete or rename it, checks its SHA-256 through that open file
#      and stops when it differs;
#   4. runs the normal Windows Installer on it (msiexec from System32), which
#      shows its own window and asks for administrator rights (UAC) once, and
#      lets go of the file and deletes the folder after it;
#   5. prints the next step.
# It runs no other downloaded code, changes no proxy or security setting, and
# installs nothing when anything above fails. Works in Windows PowerShell 5.1
# and PowerShell 7.

$HeffyRepo = 'https://github.com/arcticloud/heffy'
$HeffyAsset = 'Heffy-windows-x64.msi'
$HeffySums = 'SHA256SUMS'
$HeffyHosts = @('github.com', 'objects.githubusercontent.com', 'release-assets.githubusercontent.com')
$HeffyMaxHops = 5
$HeffyMaxSums = 64KB
$HeffyMaxMsi = 1GB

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

function Test-HeffyHop {
    # Each address the download goes to, the first one and every redirect:
    # HTTPS on port 443 to one of GitHub's release hosts, or, only when the
    # base is a test server on this computer, that same server. Throws otherwise.
    param([Uri] $Url, [Uri] $Base)
    if ($Url.IsAbsoluteUri -and -not $Url.UserInfo) {
        if ($Url.Scheme -eq 'https' -and $Url.Port -eq 443 -and $HeffyHosts -contains $Url.Host) { return }
        if ($Base.Scheme -eq 'http' -and $Base.Host -eq '127.0.0.1' -and
            $Url.Scheme -eq 'http' -and $Url.Host -eq '127.0.0.1' -and $Url.Port -eq $Base.Port) { return }
    }
    throw "Refusing to follow the download to $Url, which is not GitHub. Nothing was installed."
}

function Get-HeffyExpectedHash {
    # The one SHA-256 that SHA256SUMS gives for $Name (sha256sum format:
    # "<64 hex>  <name>" or "<64 hex> *<name>"). Throws when it is missing,
    # malformed or listed more than once.
    param([string] $Text, [string] $Name)
    $pattern = '^([0-9a-fA-F]{64}) [ *]' + [regex]::Escape($Name) + '$'
    $found = @(foreach ($line in ($Text -split "`n")) {
        $trimmed = $line.TrimEnd("`r")
        if ($trimmed -cmatch $pattern) { $Matches[1].ToUpperInvariant() }
    })
    if ($found.Count -ne 1) {
        throw "$HeffySums from the release does not list $Name exactly once, so the download cannot be checked. Nothing was installed."
    }
    return $found[0]
}

function New-HeffyClient {
    # Redirects are followed by Get-HeffyResponse, one checked hop at a time.
    Add-Type -AssemblyName System.Net.Http
    $handler = New-Object System.Net.Http.HttpClientHandler
    $handler.AllowAutoRedirect = $false
    $client = New-Object System.Net.Http.HttpClient($handler)
    $client.Timeout = [TimeSpan]::FromMinutes(30)
    $client.DefaultRequestHeaders.UserAgent.ParseAdd('heffy-install/1')
    return $client
}

function Get-HeffyResponse {
    # GET $Url and follow at most $HeffyMaxHops redirects, checking each
    # address before it is asked. Returns the response (dispose it) or throws.
    param($Client, [Uri] $Url, [Uri] $Base)
    $name = $Url.Segments[-1]
    for ($hop = 0; $hop -le $HeffyMaxHops; $hop++) {
        Test-HeffyHop $Url $Base
        try {
            $response = $Client.GetAsync($Url, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
        } catch {
            throw "Could not download $Url ($($_.Exception.Message)). Nothing was installed."
        }
        $code = [int] $response.StatusCode
        if ($code -in 301, 302, 303, 307, 308) {
            $next = $response.Headers.Location
            $response.Dispose()
            if (-not $next) { throw "$Url redirected without saying where to. Nothing was installed." }
            if (-not $next.IsAbsoluteUri) { $next = [Uri]::new($Url, $next) }
            $Url = $next
            continue
        }
        if ($code -eq 404) {
            $response.Dispose()
            throw "There is no published Heffy release with $name at $Base yet. See $HeffyRepo/releases."
        }
        if (-not $response.IsSuccessStatusCode) {
            $response.Dispose()
            throw "Could not download $Url (HTTP $code). Nothing was installed."
        }
        return $response
    }
    throw "The download of $name went through too many redirects, so it stopped. Nothing was installed."
}

function Read-HeffySums {
    # SHA256SUMS, read into memory and never written to disk, at most $HeffyMaxSums bytes.
    param($Client, [Uri] $Url, [Uri] $Base)
    $response = Get-HeffyResponse $Client $Url $Base
    try {
        $tooLarge = "$HeffySums from the release is too large to be a checksum list. Nothing was installed."
        if ($response.Content.Headers.ContentLength -gt $HeffyMaxSums) { throw $tooLarge }
        $stream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
        $buffer = New-Object byte[] ($HeffyMaxSums + 1)
        $total = 0
        while ($total -lt $buffer.Length) {
            $n = $stream.Read($buffer, $total, $buffer.Length - $total)
            if ($n -le 0) { break }
            $total += $n
        }
        if ($total -gt $HeffyMaxSums) { throw $tooLarge }
        return [Text.Encoding]::ASCII.GetString($buffer, 0, $total)
    } finally {
        $response.Dispose()
    }
}

function New-HeffyStage {
    # A new folder in TEMP, made with its permissions in place: only this
    # user, SYSTEM and Administrators, nothing inherited from TEMP.
    try { Add-Type -AssemblyName System.IO.FileSystem.AccessControl -ErrorAction Stop } catch { }
    $security = New-Object Security.AccessControl.DirectorySecurity
    $security.SetAccessRuleProtection($true, $false)
    $owners = @(
        [Security.Principal.WindowsIdentity]::GetCurrent().User,
        (New-Object Security.Principal.SecurityIdentifier 'S-1-5-18'),
        (New-Object Security.Principal.SecurityIdentifier 'S-1-5-32-544')
    )
    foreach ($sid in $owners) {
        $rule = New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl', 'ContainerInherit, ObjectInherit', 'None', 'Allow')
        $security.AddAccessRule($rule)
    }
    $path = Join-Path ([IO.Path]::GetTempPath()) ('heffy-install-' + [Guid]::NewGuid().ToString('N'))
    if ([IO.Directory]::Exists($path)) { throw "$path already exists. Nothing was installed." }
    $acl = 'System.IO.FileSystemAclExtensions' -as [type]
    if ($acl) {
        [void] $acl::Create([IO.DirectoryInfo]::new($path), $security)
    } else {
        [void] [IO.Directory]::CreateDirectory($path, $security)
    }
    return $path
}

function Save-HeffyInstaller {
    # Write the installer into $Path, a new file, and keep it open from then
    # on with handles that let nobody delete or rename it: the writer lets
    # others only read; a reader that tolerates the writer opens before the
    # writer closes; the held reader, which tolerates no writer at all (so it
    # fails if one got in), opens before that one closes. The held reader is
    # hashed against $Expected and returned: dispose it after the install.
    param($Client, [Uri] $Url, [Uri] $Base, [string] $Path, [string] $Expected)
    $tooLarge = "$HeffyAsset from the release is larger than any Heffy installer. Nothing was installed."
    $response = Get-HeffyResponse $Client $Url $Base
    try {
        if ($response.Content.Headers.ContentLength -gt $HeffyMaxMsi) { throw $tooLarge }
        $source = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
        $writer = [IO.FileStream]::new($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::Read)
        try {
            $buffer = New-Object byte[] (1MB)
            $total = 0L
            while (($n = $source.Read($buffer, 0, $buffer.Length)) -gt 0) {
                $total += $n
                if ($total -gt $HeffyMaxMsi) { throw $tooLarge }
                $writer.Write($buffer, 0, $n)
            }
            $writer.Flush($true)
            $bridge = [IO.FileStream]::new($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
        } finally {
            $writer.Dispose()
        }
    } finally {
        $response.Dispose()
    }
    try {
        $held = [IO.FileStream]::new($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    } finally {
        $bridge.Dispose()
    }
    try {
        $sha = [Security.Cryptography.SHA256]::Create()
        try { $actual = -join ($sha.ComputeHash($held) | ForEach-Object { $_.ToString('X2') }) } finally { $sha.Dispose() }
    } catch {
        $held.Dispose()
        throw
    }
    if ($actual -ne $Expected) {
        $held.Dispose()
        throw "The downloaded $HeffyAsset does not match $HeffySums (expected $Expected, got $actual). It was deleted and nothing was installed."
    }
    return $held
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
    Test-HeffySource $BaseUrl
    $stage = New-HeffyStage
    $client = $null
    $held = $null
    try {
        $client = New-HeffyClient
        Write-Host "Downloading $HeffyAsset from $BaseUrl ..."
        $sums = Read-HeffySums $client "$BaseUrl/$HeffySums" $BaseUrl
        $expected = Get-HeffyExpectedHash $sums $HeffyAsset
        $msi = Join-Path $stage $HeffyAsset
        $held = Save-HeffyInstaller $client "$BaseUrl/$HeffyAsset" $BaseUrl $msi $expected
        Write-Host "Checked: the SHA-256 of $HeffyAsset matches $HeffySums."
        Write-Host 'Starting the Heffy installer. Windows will ask for administrator rights once.'
        $code = Invoke-HeffyMsi $msi
    } finally {
        if ($held) { $held.Dispose() }
        if ($client) { $client.Dispose() }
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
