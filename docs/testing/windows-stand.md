# Windows test stand

This guide shows a contributor how to test Heffy on a clean Windows 11 machine without touching the owner's daily computer. A test stand is a machine or virtual machine that you can wipe or restore from a snapshot after every run. Keep one clean snapshot before installing Heffy, and take a new snapshot for every experiment you want to repeat.

## Pick the cheapest option that tests what you need

- **GitHub Actions Windows runner.** The existing CI workflows build the installer, run the Python tests, run the Rust client tests, run the desktop end to end fixture tests, and install and remove the MSI once. Use this for build, unit and offline tests. It cannot tell you how SmartScreen, the UAC prompt, a real microphone, real speakers, or a second monitor feel to a person.
- **Windows 11 virtual machine with Hyper-V or VMware and snapshots.** This is the best choice for a complete test pass. It can test the installer UI, UAC, SmartScreen, WebView2 windows, the tray icon, the Start menu and desktop shortcuts, screen capture, multiple monitors, audio playback, and a virtual microphone. Restore a snapshot when a test leaves settings, keys or files behind. A VM can test real audio and microphone only when you pass through a host microphone or enable the VM's audio device in both directions.
- **Cheap Windows VPS or RDP desktop.** Use this for installer and UAC basics, registry and PATH checks, and simple headless tests. It usually cannot test a real microphone or speakers, and it may not show SmartScreen the same way as a desktop. Some providers give only one virtual display, so multi monitor behaviour needs another option.

Tests that need real audio, microphone or GPU hardware are marked **needs real hardware** below. Everything else can run headless on a runner or a VM.

## Prepare a clean Windows 11 VM

1. On a Windows host with Hyper-V, open **Turn Windows features on or off**, enable **Hyper-V** and the management tools, and restart the host. In VMware, create a new Windows 11 virtual machine instead.
2. Download a Windows 11 x64 ISO from Microsoft. In Hyper-V, use **New > Virtual Machine**, choose **Generation 2**, give it at least 4 GB of memory and 60 GB of disk, create a virtual switch with a network connection, and attach the ISO. Enable the virtual TPM and Secure Boot for Windows 11.
3. Install Windows 11 with a local administrator account that is only for testing. Do not sign in with the owner's Microsoft account and do not copy any owner files into the VM.
4. Install Windows updates once, then install PowerShell 7. The Microsoft way is `winget install --id Microsoft.PowerShell --source winget`, or download the PowerShell 7 MSI from its GitHub release and install it. Check that `pwsh --version` works in a new terminal.
5. Take a snapshot called `clean-windows-11` before installing Heffy. Shut the VM down cleanly before reverting to it, or use the hypervisor's revert command while it is off.

A cloud VM follows the same idea. Create a fresh Windows 11 instance, install PowerShell 7, take a snapshot in the provider's console, and connect with RDP for the GUI steps.

## Install the MSI from a release

Download the two release files from `https://github.com/arcticloud/heffy/releases` into a new temporary folder. The installer is `Heffy-windows-x64.msi` and the checksum file is `SHA256SUMS`. Check the hash before you run the installer:

```powershell
$dir = Join-Path $env:TEMP "heffy-release"
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$base = "https://github.com/arcticloud/heffy/releases/latest/download"
Invoke-WebRequest "$base/Heffy-windows-x64.msi" -OutFile (Join-Path $dir "Heffy-windows-x64.msi")
Invoke-WebRequest "$base/SHA256SUMS" -OutFile (Join-Path $dir "SHA256SUMS")
(Get-FileHash -Algorithm SHA256 (Join-Path $dir "Heffy-windows-x64.msi")).Hash
Select-String -Path (Join-Path $dir "SHA256SUMS") -Pattern "Heffy-windows-x64.msi"
```

The two hashes must match. Then double click the MSI and click through the normal installer pages. Windows asks for administrator rights once. If SmartScreen appears on a fresh VM, note what it says and click **More info** then **Run anyway** so you can continue. For a silent install from an administrator PowerShell window, run:

```powershell
$msi = Join-Path $env:TEMP "heffy-release\Heffy-windows-x64.msi"
$log = Join-Path $env:TEMP "heffy-release\install.log"
Start-Process msiexec.exe -Wait -ArgumentList @("/i", "`"$msi`"", "/qn", "/norestart", "/l*v", "`"$log`"")
```

You can also let the smoke script download the latest release MSI for you with its `-Download` switch. That is the only network access in the script, and it goes only to the GitHub release.

## Run the smoke script

The script is `scripts/windows/smoke.ps1` and it needs PowerShell 7. First print the steps without changing anything:

```powershell
pwsh -NoProfile -File scripts\windows\smoke.ps1 -DryRun
```

Then run the real check on a machine where Heffy is installed:

```powershell
pwsh -NoProfile -File scripts\windows\smoke.ps1
```

On a clean VM you can download and install the latest release before checking it:

```powershell
pwsh -NoProfile -File scripts\windows\smoke.ps1 -Download
```

The script checks that Apps and features has one Heffy entry with an installed version, that `heffy.exe` starts from the install folder, that `heffy-cli doctor` exits 0, and that the log folder exists with no `ERROR` lines from the current run. It never reads API keys and it never calls Credential Manager. It does not send anything to the network unless you pass `-Download`.

Finish the onboarding with the Demo model before you run the script, because `heffy-cli doctor` exits 0 only when the running app has a ready brain. The Demo model needs no API key and no network. If `doctor` fails, the script prints the doctor output and exits with a non zero code.

To check that uninstall removes the install and its shortcuts, pass `-Uninstall`:

```powershell
pwsh -NoProfile -File scripts\windows\smoke.ps1 -Uninstall
```

This runs the normal checks first, then uninstalls Heffy and checks that the install folder, Start menu shortcut, desktop shortcut, machine PATH entry, sign in value and saved installer choices are gone. User data under the profile, such as settings, history and logs, stays by design. Restore the clean snapshot if you want a completely empty machine.

## Where files and logs live

- Install folder: `%ProgramFiles%\Heffy`, with programs in `%ProgramFiles%\Heffy\bin` and the bundled brain in `%ProgramFiles%\Heffy\brain`.
- App log: `%LOCALAPPDATA%\Heffy\logs\app.log`, rotated to `app.1.log` when it grows past 5 MB.
- Brain log: `%LOCALAPPDATA%\Heffy\logs\brain.log`, rotated to `brain.1.log`. Key values in both logs are replaced with `[redacted]`.
- Settings: `%APPDATA%\Heffy\settings.json`. The protected copy of the safety settings and the provider API keys live in Windows Credential Manager under the service `dev.heffy.app`.
- Local data: `%LOCALAPPDATA%\Heffy\history.json`, `memory.json`, `updates` and the WebView2 profile.
- Brain data and downloaded local models: `%USERPROFILE%\.heffy`.
- Installer check log: the path you passed to `/l*v`. The smoke script writes its own installer log under `%TEMP%` when it downloads and installs the release.

The smoke script checks only the log lines written after it starts the app. Old lines from an earlier run do not fail the check, so you can still read them when you investigate a failure.

## Walk the manual smoke path: name, request, done

Do this once on the fresh VM before you run the smoke script. It checks the normal path a new person meets and gives the running app a ready Demo brain.

1. Open Heffy from the Start menu or the desktop shortcut. The onboarding window opens and the tray icon appears.
2. On the Brain step, click **Try the demo model**, then click **Continue**. The Demo model uses no API key and no network.
3. On the Share and access step, read what leaves the computer, choose **Whole screen** or **Private mode**, click **I understand**, and allow microphone access if Windows asks.
4. On the Voice and mode step, choose **Do it for me** or **Only show me**. Click **Try your voice** and say "Heffy" if you have a microphone connected. This microphone and speech test **needs real hardware**. If you have no microphone, open **Advanced** under Listening for your voice and choose **No, I'll hold** instead of starting the wake word download.
5. If you want to test the wake word, click **Start listening** and let the 61 MB name detector download finish. Speak the name to check that the level meter moves and Heffy says it heard the name. This wake word path **needs real hardware**.
6. On the Ready step, pick a companion if you want one, optionally click **Show me** for the practice run, then click **Finish**.
7. Now run the smoke path. Press the talk key and say "open Notepad", or say "Heffy, open Notepad" if the wake word is listening, or type `open Notepad` in the panel and press Enter. Watch the panel move from **Asking** to **Done**, and check that Notepad opens without an extra question. This is the normal path from name to request to done.
8. Open `%LOCALAPPDATA%\Heffy\logs\app.log` and `brain.log` and check that the task reached done and there are no `ERROR` lines from this run.

Run `pwsh -NoProfile -File scripts\windows\smoke.ps1 -Uninstall` after this path to check the checker and then the cleanup in one pass.

## Test an upgrade if you changed packaging

Install the older release MSI first, finish onboarding, then install the newer MSI over it with `/passive` or by double clicking it. Check that Apps and features shows the new version, the saved installer choices and the sign in choice are kept, and Heffy still starts. Uninstall after the check and confirm the files are gone.

## Reset the VM after a run

The fastest reset is the clean snapshot. Shut down the VM cleanly, open Hyper-V Manager, and choose **Revert** on the `clean-windows-11` checkpoint, or restore the snapshot in VMware or your cloud provider. Start the VM again and you have a new clean machine. Take a fresh snapshot before the next test if you want to keep a mid test state.

If you cannot restore a snapshot, uninstall Heffy first, then remove these leftovers in an administrator PowerShell window:

```powershell
$msi = Join-Path $env:TEMP "heffy-release\Heffy-windows-x64.msi"
if (Test-Path $msi) { Start-Process msiexec.exe -Wait -ArgumentList @("/x", "`"$msi`"", "/qn", "/norestart") }
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$env:APPDATA\Heffy"
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$env:LOCALAPPDATA\Heffy"
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $env:USERPROFILE ".heffy")
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "HKCU:\Software\Heffy"
Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "Heffy" -ErrorAction SilentlyContinue
```

Delete any saved provider keys from Credential Manager under `dev.heffy.app` if you entered one, then remove the temporary release folder. Never reuse a VM snapshot that contains the owner's real keys or files for another person's test run.

## Headless checks and CI

The Windows GitHub Actions job already runs the headless subset: Python tests, Rust client tests, the desktop fixture tests, and one MSI install, check and uninstall. A contributor can also run `pwsh -NoProfile -File scripts\windows\smoke.ps1 -DryRun` on any runner with PowerShell 7, because it only prints the steps. The full smoke script needs a real Windows machine with the app installed, so it is a stand check rather than a Linux check.

Tests marked **needs real hardware** are the microphone and wake word checks, spoken replies and audio playback, multi monitor capture, and any GPU or WebView2 visual check. Screen capture, UIA and input fixture tests, installer checks, registry checks, PATH checks and uninstall checks do not need physical audio hardware.
