# Install Heffy on Windows from the latest GitHub release.
#
#   irm https://raw.githubusercontent.com/arcticloud/heffy/main/scripts/install.ps1 | iex
#
# What it does, and nothing else:
#   1. reads SHA256SUMS from the release (the latest one, or the tag in
#      $env:HEFFY_VERSION, e.g. v0.2.0) into memory and takes the one line
#      for Heffy-windows-x64.msi;
#   2. downloads the installer into a new folder only this user, SYSTEM and
#      Administrators may open, and holds that folder open (it is checked not
#      to be a link, to sit at its real path and to be empty) until the
#      install is over. Every redirect is checked before it is followed: only
#      HTTPS to github.com, objects.githubusercontent.com or
#      release-assets.githubusercontent.com. No proxy is used, whatever
#      Windows, the user or the environment has set, and GitHub's certificate
#      must chain to a root the whole computer trusts (LocalMachine), not one
#      only this user added;
#   3. keeps the installer open from the moment it is written, so nothing can
#      change, delete or rename it, checks its SHA-256 through that open file
#      and stops when it differs;
#   4. runs the normal Windows Installer on it (msiexec from System32), which
#      shows its own window and asks for administrator rights (UAC) once, and
#      lets go of the folder and the file and deletes both after it (the file
#      and then the empty folder, never recursively);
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

function Test-HeffyElevated {
    # True when this PowerShell runs as administrator (an elevated token).
    $principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-HeffySids {
    # Who may use the folders this script makes: SYSTEM and Administrators, and,
    # when it does not run as administrator, this user too. Elevated, the same
    # user's unelevated programs are left out, because the installer is run with
    # more rights than they have.
    param([bool] $Elevated)
    $sids = @('S-1-5-18', 'S-1-5-32-544')
    if (-not $Elevated) { $sids += [Security.Principal.WindowsIdentity]::GetCurrent().User.Value }
    return $sids
}

function Get-HeffyWorkRoot {
    # Where the download folder goes: the user's TEMP, or, as administrator, the
    # computer's own Temp folder, which unelevated programs cannot write to.
    if (Test-HeffyElevated) { return Join-Path $env:SystemRoot 'Temp' }
    return [IO.Path]::GetTempPath()
}

function New-HeffySecureDir {
    # A new folder made with its permissions in place: exactly $Sids, nothing
    # inherited. Throws when it already exists.
    param([string] $Path, $Sids)
    if ([IO.Directory]::Exists($Path)) { throw "$Path already exists. Nothing was installed." }
    $security = New-Object Security.AccessControl.DirectorySecurity
    $security.SetAccessRuleProtection($true, $false)
    foreach ($value in $Sids) {
        $sid = New-Object Security.Principal.SecurityIdentifier $value
        $rule = New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl', 'ContainerInherit, ObjectInherit', 'None', 'Allow')
        $security.AddAccessRule($rule)
    }
    $acl = 'System.IO.FileSystemAclExtensions' -as [type]
    if ($acl) {
        [void] $acl::Create([IO.DirectoryInfo]::new($Path), $security)
    } else {
        [void] [IO.Directory]::CreateDirectory($Path, $security)
    }
    return $Path
}

function Initialize-HeffyNative {
    # Two small helpers PowerShell cannot do alone: open a folder without
    # letting anyone rename or delete it (and see whether it is a link and where
    # it really is), and decide whether GitHub's certificate ends at a root the
    # whole computer trusts.
    if ('HeffyNative' -as [type]) { return }
    # Windows PowerShell compiles this with csc.exe: it writes the source and the
    # library into TEMP and loads the library from there. When this runs as
    # administrator, TEMP is open to the same user's unelevated programs, so the
    # files are made in a folder only SYSTEM and Administrators can use. (PowerShell
    # 7 compiles in memory and writes nothing.)
    $work = $null
    $saved = $null
    if ($PSVersionTable.PSEdition -ne 'Core' -and (Test-HeffyElevated)) {
        $root = Get-HeffyWorkRoot
        # The compiler's files go when this PowerShell ends, so the empty folder of
        # an earlier run is removed now (never recursive; a link is removed itself).
        try { foreach ($old in [IO.Directory]::GetDirectories($root, 'heffy-compile-*')) { try { [IO.Directory]::Delete($old) } catch { } } } catch { }
        $work = New-HeffySecureDir (Join-Path $root ('heffy-compile-' + [Guid]::NewGuid().ToString('N'))) (Get-HeffySids $true)
        $saved = @($env:TEMP, $env:TMP)
        $env:TEMP = $work
        $env:TMP = $work
    }
    try {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Net.Security;
using System.Runtime.InteropServices;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using Microsoft.Win32.SafeHandles;

public static class HeffyNative
{
    [StructLayout(LayoutKind.Sequential)]
    struct Stamp { public uint Low; public uint High; }

    [StructLayout(LayoutKind.Sequential)]
    struct ByHandleInfo
    {
        public uint Attributes;
        public Stamp Created, Accessed, Written;
        public uint Volume, SizeHigh, SizeLow, Links, IndexHigh, IndexLow;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr security,
        uint disposition, uint flags, IntPtr template);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetFileInformationByHandle(SafeFileHandle handle, out ByHandleInfo info);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint GetFinalPathNameByHandleW(SafeFileHandle handle, StringBuilder path, uint size, uint flags);

    // A folder opened for reading, sharing read only. While the handle is open
    // nobody can open it for writing (so not turn it into a link in place),
    // rename, move or delete it, or any folder above it; others can still read
    // what is inside. (An open for attributes only would not count: Windows lets
    // those pass any sharing rule.) With follow = false a link is opened itself,
    // not what it points to.
    public static SafeFileHandle Open(string path, bool follow)
    {
        uint flags = 0x02000000 | (follow ? 0u : 0x00200000u); // BACKUP_SEMANTICS, OPEN_REPARSE_POINT
        SafeFileHandle h = CreateFileW(path, 0x80000000, 1, IntPtr.Zero, 3, flags, IntPtr.Zero);
        if (h.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not open " + path);
        return h;
    }

    public static bool IsLink(SafeFileHandle handle)
    {
        ByHandleInfo info;
        if (!GetFileInformationByHandle(handle, out info)) throw new Win32Exception(Marshal.GetLastWin32Error());
        return (info.Attributes & 0x400) != 0;
    }

    // Where the handle really is, links resolved, as C:\... (null for a network path).
    public static string FinalPath(SafeFileHandle handle)
    {
        StringBuilder text = new StringBuilder(1024);
        uint n = GetFinalPathNameByHandleW(handle, text, (uint)text.Capacity, 0);
        if (n == 0 || n >= text.Capacity) throw new Win32Exception(Marshal.GetLastWin32Error());
        string path = text.ToString();
        if (path.StartsWith("\\\\?\\UNC\\", StringComparison.OrdinalIgnoreCase)) return null;
        return path.StartsWith("\\\\?\\") ? path.Substring(4) : path;
    }

    static bool In(X509Certificate2 root, StoreName name)
    {
        X509Store store = new X509Store(name, StoreLocation.LocalMachine);
        try
        {
            store.Open(OpenFlags.ReadOnly | OpenFlags.OpenExistingOnly);
            return store.Certificates.Find(X509FindType.FindByThumbprint, root.Thumbprint, false).Count > 0;
        }
        catch (Exception) { return false; }
        finally { store.Close(); }
    }

    // The certificate callback: Windows found no error with the chain and the
    // name, and the chain ends at a root that is in the computer's own store
    // (changing it takes administrator rights), not one this user added.
    public static bool TrustedByComputer(object request, X509Certificate2 cert, X509Chain chain, SslPolicyErrors errors)
    {
        if (errors != SslPolicyErrors.None || chain == null || chain.ChainElements.Count == 0) return false;
        X509Certificate2 root = chain.ChainElements[chain.ChainElements.Count - 1].Certificate;
        return In(root, StoreName.Root) || In(root, StoreName.AuthRoot);
    }
}
'@
    } finally {
        if ($work) {
            $env:TEMP = $saved[0]
            $env:TMP = $saved[1]
            try { foreach ($f in [IO.Directory]::GetFiles($work)) { try { [IO.File]::Delete($f) } catch { } } } catch { }
            try { [IO.Directory]::Delete($work) } catch { }
        }
    }
}

function New-HeffyHandler {
    # No proxy, whatever Windows, the user or the environment has set; no
    # automatic redirects (Get-HeffyResponse follows them one checked hop at a
    # time); GitHub's certificate must end at a root the computer itself trusts.
    Add-Type -AssemblyName System.Net.Http
    Initialize-HeffyNative
    $handler = New-Object System.Net.Http.HttpClientHandler
    $handler.UseProxy = $false
    $handler.Proxy = $null
    $handler.AllowAutoRedirect = $false
    if (-not $handler.PSObject.Properties['ServerCertificateCustomValidationCallback']) {
        throw 'This Windows PowerShell is too old to check the download safely. Update Windows, or run this in PowerShell 7. Nothing was installed.'
    }
    $callback = [Func[Net.Http.HttpRequestMessage, Security.Cryptography.X509Certificates.X509Certificate2, Security.Cryptography.X509Certificates.X509Chain, Net.Security.SslPolicyErrors, bool]]
    $handler.ServerCertificateCustomValidationCallback = [HeffyNative].GetMethod('TrustedByComputer').CreateDelegate($callback)
    return $handler
}

function New-HeffyClient {
    $client = New-Object System.Net.Http.HttpClient((New-HeffyHandler))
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

function Get-HeffyAccess {
    param([string] $Path)
    $acl = 'System.IO.FileSystemAclExtensions' -as [type]
    if ($acl) { return $acl::GetAccessControl([IO.DirectoryInfo]::new($Path)) }
    return [IO.Directory]::GetAccessControl($Path)
}

function Open-HeffyStage {
    # Open the download folder $Path and keep it open, so nobody can rename,
    # move, delete or replace it (or a folder above it) with a link until the
    # handle is disposed. Only then is it checked: not a link, really at
    # $Path, empty, and with exactly the permissions made for it. A folder
    # swapped in before this point fails one of these. Returns the handle.
    param([string] $Path)
    $handle = [HeffyNative]::Open($Path, $false)
    try {
        if ([HeffyNative]::IsLink($handle)) { throw 'it is a link' }
        $real = [HeffyNative]::FinalPath($handle)
        if (-not $real -or $real -ine $Path) { throw "it is really at $real" }
        if ([IO.Directory]::GetFileSystemEntries($Path).Length -ne 0) { throw 'it is not empty' }
        $acl = Get-HeffyAccess $Path
        $want = Get-HeffyStageSids
        $rules = @($acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier]) | ForEach-Object { $_.IdentityReference.Value } | Sort-Object -Unique)
        if (-not $acl.AreAccessRulesProtected -or (($rules -join ',') -ne ($want -join ','))) { throw 'its permissions are not the ones made for it' }
    } catch {
        $handle.Dispose()
        throw "The download folder $Path cannot be trusted ($($_.Exception.Message)), so the download was stopped. Nothing was installed."
    }
    return $handle
}

function Get-HeffyStageSids {
    return @((Get-HeffySids (Test-HeffyElevated)) | Sort-Object -Unique)
}

function New-HeffyStage {
    # A new folder in the work root (Get-HeffyWorkRoot), made with its permissions
    # in place and then held
    # open (Open-HeffyStage). TEMP itself is first resolved to where it really
    # is, so a link or an 8.3 name in the way cannot move the folder later.
    # Returns @{ Path; Handle }: dispose Handle when the install is over.
    Initialize-HeffyNative
    try { Add-Type -AssemblyName System.IO.FileSystem.AccessControl -ErrorAction Stop } catch { }
    $probe = [HeffyNative]::Open((Get-HeffyWorkRoot), $true)
    try { $temp = [HeffyNative]::FinalPath($probe) } finally { $probe.Dispose() }
    if (-not $temp) { throw 'The TEMP folder is on a network path, so Heffy cannot be installed from it. Nothing was installed.' }
    $path = Join-Path $temp ('heffy-install-' + [Guid]::NewGuid().ToString('N'))
    [void] (New-HeffySecureDir $path (Get-HeffyStageSids))
    try {
        $handle = Open-HeffyStage $path
    } catch {
        # A link is removed itself, never followed; an empty folder is removed.
        try { [IO.Directory]::Delete($path) } catch { }
        throw
    }
    return @{ Path = $path; Handle = $handle }
}

function Assert-HeffyStage {
    # The download folder, which is held open, is still no link and still at its
    # real path; and, when $File is given (an open stream of the installer), so
    # is the installer. Throws otherwise.
    param($Stage, [string] $Path, $File)
    $why = $null
    if ([HeffyNative]::IsLink($Stage.Handle)) { $why = 'it became a link' }
    elseif ([HeffyNative]::FinalPath($Stage.Handle) -ine $Stage.Path) { $why = 'it moved' }
    elseif ($File) {
        if ([HeffyNative]::IsLink($File.SafeFileHandle)) { $why = 'the installer is a link' }
        elseif ([HeffyNative]::FinalPath($File.SafeFileHandle) -ine $Path) { $why = 'the installer is not where it was written' }
    }
    if ($why) { throw "The download folder $($Stage.Path) cannot be trusted ($why), so the install was stopped. Nothing was installed." }
}

function New-HeffyInstallerFile {
    # The installer's file, made empty at once and kept open for writing, so the
    # download folder is never empty while the downloads run: Windows does not
    # turn a folder with something in it into a link.
    param($Stage, [string] $Path)
    $writer = [IO.FileStream]::new($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::Read)
    try { Assert-HeffyStage $Stage $Path $writer } catch { $writer.Dispose(); throw }
    return $writer
}

function Save-HeffyInstaller {
    # Write the installer into $Path, which $Writer already made, and keep it open from then and keep it open from then
    # on with handles that let nobody delete or rename it: the writer lets
    # others only read; a reader that tolerates the writer opens before the
    # writer closes; the held reader, which tolerates no writer at all (so it
    # fails if one got in), opens before that one closes. The held reader is
    # hashed against $Expected and returned: dispose it after the install.
    param($Client, [Uri] $Url, [Uri] $Base, [string] $Path, [string] $Expected, $Writer, $Stage)
    $tooLarge = "$HeffyAsset from the release is larger than any Heffy installer. Nothing was installed."
    $response = Get-HeffyResponse $Client $Url $Base
    try {
        if ($response.Content.Headers.ContentLength -gt $HeffyMaxMsi) { throw $tooLarge }
        $source = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
        $writer = $Writer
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
        Assert-HeffyStage $Stage $Path $held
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

function Remove-HeffyStage {
    # Only what this script made, and never recursive: PowerShell 5.1 follows a
    # link into its target when it deletes recursively. The installer file goes
    # first, while the folder is still held, and only if the folder is still no
    # link and still where it was; then the empty folder (or a link standing in
    # for it, which is removed itself, not followed).
    param($Stage, [string] $Msi)
    if ($Msi) { try { Assert-HeffyStage $Stage $Msi $null; [IO.File]::Delete($Msi) } catch { } }
    $Stage.Handle.Dispose()
    try { [IO.Directory]::Delete($Stage.Path) } catch { }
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
    $stage = $null
    $client = $null
    $held = $null
    $writer = $null
    $msi = $null
    try {
        $stage = New-HeffyStage
        $msi = Join-Path $stage.Path $HeffyAsset
        $writer = New-HeffyInstallerFile $stage $msi
        $client = New-HeffyClient
        Write-Host "Downloading $HeffyAsset from $BaseUrl ..."
        $sums = Read-HeffySums $client "$BaseUrl/$HeffySums" $BaseUrl
        $expected = Get-HeffyExpectedHash $sums $HeffyAsset
        $held = Save-HeffyInstaller $client "$BaseUrl/$HeffyAsset" $BaseUrl $msi $expected $writer $stage
        Write-Host "Checked: the SHA-256 of $HeffyAsset matches $HeffySums."
        Write-Host 'Starting the Heffy installer. Windows will ask for administrator rights once.'
        Assert-HeffyStage $stage $msi $held
        $code = Invoke-HeffyMsi $msi
    } finally {
        if ($writer) { $writer.Dispose() }
        if ($held) { $held.Dispose() }
        if ($client) { $client.Dispose() }
        if ($stage) { Remove-HeffyStage $stage $msi }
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
