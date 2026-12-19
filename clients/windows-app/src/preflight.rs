//! Installer/first-run preflight: the stable reason codes shared with the
//! doctor (`src/heffy/preflight_codes.py`).
//!
//! When Heffy cannot run on a PC, the person sees one plain sentence that
//! says what is wrong and one action to fix it, never a raw installer number
//! or API error. The same codes are in the structured `heffy-cli doctor
//! --json` report (`tests/test_preflight_codes.py` parses this file and fails
//! if the two lists drift apart).
//!
//! Every check takes a `Facts` value, so the whole table is tested offline
//! with a fake environment and without reading this PC's files or registry.
//! Only `inspect_app()` reads live values, and only for the codes that can
//! stop the desktop app. `heffy_running_blocks_upgrade`,
//! `old_version_blocks_upgrade` and `uac_declined` are installer/upgrade
//! conditions; the app does not fail on them (a second launch opens the
//! running app's panel, and an upgrade is the installer's job). In the
//! update waiter `uac_declined` and `old_version_blocks_upgrade` are mapped
//! from real outcomes (`upgrade_outcome`); `heffy_running_blocks_upgrade`
//! remains an explicit deferral until the MSI itself is tested.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Minimum Windows build: Windows 10 (1507), build 10240. Windows 11 also
/// reports major version 10 with a build of 22000 or later.
pub const MIN_WINDOWS_BUILD: u32 = 10_240;
/// Minimum free disk space in bytes: 2 GB on every volume Heffy uses.
pub const MIN_FREE_DISK_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    UnsupportedWindows,
    UnsupportedArch,
    SMode,
    LowDisk,
    WebView2Missing,
    HeffyRunningBlocksUpgrade,
    OldVersionBlocksUpgrade,
    NoPermission,
    UacDeclined,
}

/// Every code in precedence order.
pub const ALL: [Code; 9] = [
    Code::UnsupportedWindows,
    Code::UnsupportedArch,
    Code::SMode,
    Code::LowDisk,
    Code::WebView2Missing,
    Code::NoPermission,
    Code::UacDeclined,
    Code::HeffyRunningBlocksUpgrade,
    Code::OldVersionBlocksUpgrade,
];

impl Code {
    /// The stable machine-readable name, identical in Python.
    #[rustfmt::skip]
    pub const fn name(self) -> &'static str {
        match self {
            Code::UnsupportedWindows => "unsupported_windows",
            Code::UnsupportedArch => "unsupported_arch",
            Code::SMode => "s_mode",
            Code::LowDisk => "low_disk",
            Code::WebView2Missing => "webview2_missing",
            Code::HeffyRunningBlocksUpgrade => "heffy_running_blocks_upgrade",
            Code::OldVersionBlocksUpgrade => "old_version_blocks_upgrade",
            Code::NoPermission => "no_permission",
            Code::UacDeclined => "uac_declined",
        }
    }
}

/// One plain sentence saying what is wrong, and one action to fix it.
#[rustfmt::skip]
pub fn message(code: Code) -> (&'static str, &'static str) {
    match code {
        Code::UnsupportedWindows => ("Heffy needs Windows 10 or Windows 11, and this PC runs a different version of Windows.", "Install Heffy on a PC with Windows 10 or Windows 11, then start it again."),
        Code::UnsupportedArch => ("Heffy needs a 64-bit x64 version of Windows, and this PC has a different processor type.", "Install Heffy on a PC with a 64-bit x64 processor, then start it again."),
        Code::SMode => ("This PC is in S mode, which only allows apps from the Microsoft Store, so Heffy cannot run here.", "Open Settings > System > Activation, switch out of S mode, then install Heffy again."),
        Code::LowDisk => ("This PC does not have enough free disk space to set up Heffy.", "Free at least 2 GB of space on the drive where Heffy is installed and saves your data, then start Heffy again."),
        Code::WebView2Missing => ("Heffy needs the Microsoft Edge WebView2 Runtime to show its windows, and it is not installed on this PC.", "Install the Microsoft Edge WebView2 Runtime from Microsoft's website, then start Heffy again."),
        Code::HeffyRunningBlocksUpgrade => ("Heffy is still running, and it must be closed before it can be updated.", "Quit Heffy from its tray icon, then run the installer again."),
        Code::OldVersionBlocksUpgrade => ("A newer version of Heffy is already installed, so this older version cannot replace it.", "Start the newer installed version of Heffy from the Start menu, or uninstall it before installing this one."),
        Code::NoPermission => ("Heffy does not have permission to write to its data folder, so it cannot save your settings.", "Start Heffy from the Start menu as your usual Windows user, or ask an administrator to repair the folder's permissions."),
        Code::UacDeclined => ("Heffy needs your permission to finish installing, and the permission prompt was cancelled.", "Run the Heffy installer again and choose Yes when Windows asks for permission."),
    }
}

/// The exact two-line text shown to a person: one sentence and one action.
pub fn plain(code: Code) -> String {
    let (sentence, action) = message(code);
    format!("{sentence}\n\n{action}")
}

/// A diagnostic line for logs and `doctor`: fixed code and fixed words only,
/// never a path, a file's contents or a secret.
pub fn diagnostic(code: Code) -> String {
    let (sentence, action) = message(code);
    format!("{}\n{}\n{}", code.name(), sentence, action)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    X64,
    Arm64,
    X86,
    Other,
}

/// What the checks saw. Tests build a happy value and change one field per
/// reason code; live code fills it from this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub windows_major: u32,
    pub windows_build: u32,
    pub arch: Arch,
    pub s_mode: bool,
    pub free_disk_bytes: u64,
    /// False when every destination volume probe failed: unknown space is
    /// not the same thing as too little space.
    pub disk_space_known: bool,
    pub webview2_installed: bool,
    pub heffy_running: bool,
    pub old_version_blocks_upgrade: bool,
    pub can_write_data_dir: bool,
    pub uac_declined: bool,
    /// True only for first-run setup. A later launch of an installed app
    /// must not be stopped because free space dropped below the setup minimum.
    pub first_run: bool,
}

impl Facts {
    /// A PC on which Heffy runs: Windows 10/11 x64, enough disk, WebView2
    /// present, data folder writable, no upgrade in progress.
    pub fn supported() -> Facts {
        Facts {
            windows_major: 10,
            windows_build: 22_631,
            arch: Arch::X64,
            s_mode: false,
            free_disk_bytes: 8 * 1024 * 1024 * 1024,
            disk_space_known: true,
            webview2_installed: true,
            heffy_running: false,
            old_version_blocks_upgrade: false,
            can_write_data_dir: true,
            uac_declined: false,
            first_run: true,
        }
    }
}

/// The first reason Heffy cannot run, or `None` when this PC is ready.
/// The order is the order of [`ALL`].
pub fn blocker(facts: &Facts) -> Option<Code> {
    if facts.windows_major < 10 || (facts.windows_major == 10 && facts.windows_build < MIN_WINDOWS_BUILD) {
        return Some(Code::UnsupportedWindows);
    }
    if facts.arch != Arch::X64 {
        return Some(Code::UnsupportedArch);
    }
    if facts.s_mode {
        return Some(Code::SMode);
    }
    if facts.first_run && facts.disk_space_known && facts.free_disk_bytes < MIN_FREE_DISK_BYTES {
        return Some(Code::LowDisk);
    }
    if !facts.webview2_installed {
        return Some(Code::WebView2Missing);
    }
    if !facts.can_write_data_dir {
        return Some(Code::NoPermission);
    }
    if facts.uac_declined {
        return Some(Code::UacDeclined);
    }
    if facts.heffy_running {
        return Some(Code::HeffyRunningBlocksUpgrade);
    }
    if facts.old_version_blocks_upgrade {
        return Some(Code::OldVersionBlocksUpgrade);
    }
    None
}

/// Maps an update-waiter outcome that has a stable code. Reading the actual
/// `msiexec` exit code is production code in `update::finish_in`; a stale
/// newer installed version is detected there too. `heffy_running_blocks_upgrade`
/// stays an explicit deferral until the MSI itself can be tested.
pub fn upgrade_outcome(msi_exit: i32, installed_newer: bool) -> Option<Code> {
    if installed_newer {
        return Some(Code::OldVersionBlocksUpgrade);
    }
    if msi_exit == 1602 {
        return Some(Code::UacDeclined);
    }
    None
}

/// The map from `PROCESSOR_ARCHITECTURE` (or `PROCESSOR_ARCHITEW6432`) to an
/// architecture; anything but x64 is refused by the app's message.
fn arch_from_env(processor: Option<&str>, w6432: Option<&str>) -> Arch {
    let name = w6432.or(processor).unwrap_or("").trim().to_ascii_uppercase();
    match name.as_str() {
        "AMD64" | "X86_64" => Arch::X64,
        "ARM64" | "AARCH64" => Arch::Arm64,
        "X86" | "I386" | "I686" => Arch::X86,
        _ => Arch::Other,
    }
}

/// Which code, if any, this launch should show. `None` means continue with no
/// window and no question. Headless/self-test runs, the update hand-off and
/// the home-repair helper skip the gate. This is pure so the startup dispatch
/// is tested offline.
pub fn startup_action(args: &[String], facts: Option<&Facts>) -> Option<Code> {
    if args.iter().any(|a| {
        matches!(a.as_str(), "--headless-test" | "--self-test")
            || a == crate::update::FINISH_FLAG
            || a == "--repair-home-access"
    }) {
        return None;
    }
    facts.and_then(blocker)
}

/// Runs at the start of the first desktop-app instance, after the
/// single-instance guard has forwarded a second launch to the running app.
/// On a ready PC it does nothing at all: no window, no question, no extra
/// click. Otherwise it shows one plain sentence and one action, then ends
/// the process.
pub fn startup_gate(args: &[String]) {
    if let Some(code) = startup_action(args, inspect_app().as_ref()) {
        crate::ui::fatal(&plain(code));
        std::process::exit(1);
    }
}

/// The folders whose free space is checked: the roaming data folder, the
/// local data folder and the folder the program runs from. Redirected
/// folders and a non-system install drive are probed where they really are.
pub fn disk_destinations(data_dir: &Path, local_dir: &Path, exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = vec![data_dir.to_path_buf(), local_dir.to_path_buf()];
    if let Some(dir) = exe_dir {
        dirs.push(dir.to_path_buf());
    }
    dirs
}

/// Minimum free bytes over the destinations that answered, and whether any
/// probe succeeded. A failed probe is not reported as zero free space.
pub fn probe_disk(destinations: &[PathBuf], probe: impl Fn(&Path) -> Option<u64>) -> (u64, bool) {
    let mut min: Option<u64> = None;
    for dir in destinations {
        if let Some(free) = probe(dir) {
            min = Some(min.map_or(free, |m| m.min(free)));
        }
    }
    match min {
        Some(free) => (free, true),
        None => (0, false),
    }
}

/// The nearest folder that exists at or above `path`, so a data folder not
/// made yet is probed on the volume where it will be created.
pub fn nearest_existing(path: &Path) -> Option<PathBuf> {
    path.ancestors().find(|p| p.exists()).map(Path::to_path_buf)
}

#[cfg(windows)]
fn inspect_app() -> Option<Facts> {
    let data_dir = crate::settings::data_dir();
    let local_dir = crate::settings::local_dir();
    let first_run = !data_dir.join(crate::settings::FILE).exists();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let destinations = disk_destinations(&data_dir, &local_dir, exe_dir.as_deref());
    let (free_disk_bytes, disk_space_known) = probe_disk(&destinations, free_bytes_at);
    Some(Facts {
        windows_major: windows_version().0,
        windows_build: windows_version().1,
        arch: arch_from_env(
            std::env::var("PROCESSOR_ARCHITECTURE").ok().as_deref(),
            std::env::var("PROCESSOR_ARCHITEW6432").ok().as_deref(),
        ),
        s_mode: s_mode_enabled(),
        free_disk_bytes,
        disk_space_known,
        webview2_installed: webview2_installed(),
        // A second launch opens the running app's panel instead of failing;
        // these two are installer/upgrade conditions mapped in upgrade_outcome.
        heffy_running: false,
        old_version_blocks_upgrade: false,
        can_write_data_dir: data_dir_writable_in(&data_dir),
        uac_declined: false,
        first_run,
    })
}

#[cfg(not(windows))]
fn inspect_app() -> Option<Facts> {
    None
}

#[cfg(windows)]
fn windows_version() -> (u32, u32) {
    #[repr(C)]
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform_id: u32,
        csd: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
    }
    let mut info: OsVersionInfoW = unsafe { std::mem::zeroed() };
    info.size = std::mem::size_of::<OsVersionInfoW>() as u32;
    // SAFETY: the buffer is sized by its first field, as RtlGetVersion requires.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status == 0 { (info.major, info.build) } else { (10, 0) }
}

#[cfg(windows)]
fn s_mode_enabled() -> bool {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::HSTRING;

    let key = HSTRING::from(r"SYSTEM\CurrentControlSet\Control\CI\Policy");
    let name = HSTRING::from("SkuPolicyRequired");
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &key,
            &name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    r.is_ok() && value == 1
}

/// Free bytes on the volume that actually holds `path` (its nearest existing
/// folder), or `None` when Windows cannot answer. Never `Some(0)` on failure.
#[cfg(windows)]
fn free_bytes_at(path: &Path) -> Option<u64> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            available: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }
    let existing = nearest_existing(path)?;
    let wide: Vec<u16> = existing.to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let mut available: u64 = 0;
    // SAFETY: a NUL-terminated path and a live output integer.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 { Some(available) } else { None }
}

/// A real WebView2 runtime version: three or four dot-separated ASCII
/// numbers, a positive first number and not all zeros. Rejects stale
/// placeholders, junk and truncated strings.
pub fn valid_webview2_version(text: &str) -> bool {
    let v = text.trim();
    if v.is_empty() || v.len() > 64 {
        return false;
    }
    let parts: Vec<&str> = v.split('.').collect();
    if !(3..=4).contains(&parts.len()) {
        return false;
    }
    let mut first = 0u32;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 5 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let Ok(n) = part.parse::<u32>() else {
            return false;
        };
        if i == 0 {
            first = n;
        }
    }
    first > 0
}

/// WebView2 is available when Microsoft's loader finds a real runtime for
/// this user. It checks the registry entries itself and fails on malformed
/// or stale values, so a leftover version string does not pass.
#[cfg(windows)]
fn webview2_installed() -> bool {
    use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::core::{PCWSTR, PWSTR};

    let mut version = PWSTR::null();
    let hr = unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) };
    if hr.is_err() || version.is_null() {
        return false;
    }
    let mut len = 0usize;
    // SAFETY: the loader returned a NUL-terminated string owned by COM.
    unsafe {
        while len < 128 && *version.0.add(len) != 0 {
            len += 1;
        }
    }
    let text = unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(version.0, len)) };
    // SAFETY: the pointer came from the loader and is freed once with COM's allocator.
    unsafe {
        CoTaskMemFree(Some(version.0 as *const core::ffi::c_void));
    }
    valid_webview2_version(&text)
}

/// Whether the app's own data folder can be written to. The probe file has a
/// unique name, so a leftover file from a reused PID never blocks start-up;
/// it is removed and the removal is verified. It holds no data.
fn data_dir_writable_in(dir: &Path) -> bool {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for _ in 0..16 {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let probe = dir.join(format!(".heffy-preflight-{}-{stamp}-{n}", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
            Ok(file) => {
                drop(file);
                return std::fs::remove_file(&probe).is_ok() && !probe.exists();
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const JARGON: [&str; 8] = [
        "hresult",
        "0x",
        "msi",
        "stack trace",
        "exception",
        "traceback",
        "win32 error",
        "error code",
    ];

    #[test]
    fn every_code_has_one_plain_sentence_and_one_action() {
        let mut seen = HashSet::new();
        for code in ALL {
            assert!(seen.insert(code.name()), "two codes share the name {}", code.name());
            let (sentence, action) = message(code);
            for text in [sentence, action] {
                assert!(text.len() > 20, "{text}");
                assert!(text.chars().next().is_some_and(|c| c.is_uppercase()), "{text}");
                assert!(text.ends_with('.'), "{text}");
                let low = text.to_ascii_lowercase();
                for word in JARGON {
                    assert!(!low.contains(word), "{word} in {text}");
                }
                assert!(!text.contains('{') && !text.contains('}'), "{text}");
            }
            assert_ne!(sentence, action);
        }
        assert_eq!(seen.len(), ALL.len());
    }

    #[test]
    fn every_code_comes_from_a_fake_environment() {
        let cases: [(Code, fn(&mut Facts)); 9] = [
            (Code::UnsupportedWindows, |f| {
                f.windows_major = 6;
                f.windows_build = 7601;
            }),
            (Code::UnsupportedArch, |f| f.arch = Arch::Arm64),
            (Code::SMode, |f| f.s_mode = true),
            (Code::LowDisk, |f| f.free_disk_bytes = MIN_FREE_DISK_BYTES - 1),
            (Code::WebView2Missing, |f| f.webview2_installed = false),
            (Code::HeffyRunningBlocksUpgrade, |f| f.heffy_running = true),
            (Code::OldVersionBlocksUpgrade, |f| f.old_version_blocks_upgrade = true),
            (Code::NoPermission, |f| f.can_write_data_dir = false),
            (Code::UacDeclined, |f| f.uac_declined = true),
        ];
        for (code, change) in cases {
            let mut facts = Facts::supported();
            change(&mut facts);
            assert_eq!(blocker(&facts), Some(code), "{code:?}");
            let (sentence, action) = message(code);
            let text = diagnostic(code);
            assert!(text.contains(code.name()) && text.contains(sentence) && text.contains(action));
        }
    }

    #[test]
    fn the_happy_path_has_no_blocker_and_nothing_to_show() {
        assert_eq!(blocker(&Facts::supported()), None);
    }

    #[test]
    fn windows_ten_and_eleven_pass_and_older_or_lower_builds_are_refused() {
        let mut f = Facts::supported();
        f.windows_major = 10;
        f.windows_build = MIN_WINDOWS_BUILD;
        assert_eq!(blocker(&f), None);
        f.windows_build = 22_000; // Windows 11
        assert_eq!(blocker(&f), None);
        f.windows_build = MIN_WINDOWS_BUILD - 1;
        assert_eq!(blocker(&f), Some(Code::UnsupportedWindows));
        f.windows_major = 6;
        f.windows_build = 7601;
        assert_eq!(blocker(&f), Some(Code::UnsupportedWindows));
    }

    #[test]
    fn only_x64_is_accepted_and_arch_names_are_read_the_way_windows_writes_them() {
        assert_eq!(arch_from_env(Some("AMD64"), None), Arch::X64);
        assert_eq!(arch_from_env(Some("x86"), Some("AMD64")), Arch::X64);
        assert_eq!(arch_from_env(Some("ARM64"), None), Arch::Arm64);
        assert_eq!(arch_from_env(Some("x86"), None), Arch::X86);
        assert_eq!(arch_from_env(None, None), Arch::Other);
        for arch in [Arch::Arm64, Arch::X86, Arch::Other] {
            let mut f = Facts::supported();
            f.arch = arch;
            assert_eq!(blocker(&f), Some(Code::UnsupportedArch));
        }
    }

    #[test]
    fn diagnostics_are_only_fixed_words_and_never_paths_or_secrets() {
        let mut f = Facts::supported();
        f.can_write_data_dir = false;
        f.heffy_running = true;
        assert_eq!(blocker(&f), Some(Code::NoPermission));
        let text = diagnostic(Code::NoPermission);
        let key_like = concat!("s", "k-");
        assert!(!text.contains("C:\\") && !text.contains("Users\\") && !text.contains(key_like));
        assert!(plain(Code::LowDisk).contains("\n\n"));
        assert_eq!(
            plain(Code::LowDisk),
            format!("{}\n\n{}", message(Code::LowDisk).0, message(Code::LowDisk).1)
        );
    }

    #[test]
    fn setup_space_is_checked_only_on_the_first_run() {
        let mut f = Facts::supported();
        f.free_disk_bytes = MIN_FREE_DISK_BYTES - 1;
        assert_eq!(blocker(&f), Some(Code::LowDisk));
        f.first_run = false;
        assert_eq!(
            blocker(&f),
            None,
            "a later launch must open the app even with little free space"
        );
        f.first_run = true;
        f.disk_space_known = false;
        assert_eq!(blocker(&f), None, "a failed disk probe is not reported as low space");
    }

    #[test]
    fn disk_probe_checks_every_destination_and_tells_failure_from_low_space() {
        let dests = disk_destinations(
            Path::new(r"D:\RedirectedRoaming\Heffy"),
            Path::new(r"E:\RedirectedLocal\Heffy"),
            Some(Path::new(r"F:\Apps\Heffy\bin")),
        );
        assert_eq!(dests.len(), 3);
        let probe = |p: &Path| -> Option<u64> {
            let s = p.to_string_lossy();
            if s.starts_with(r"D:\") {
                Some(9 * 1024 * 1024 * 1024)
            } else if s.starts_with(r"E:\") {
                Some(100)
            } else {
                Some(8 * 1024 * 1024 * 1024)
            }
        };
        assert_eq!(probe_disk(&dests, probe), (100, true));
        let one_failed = |p: &Path| {
            if p.to_string_lossy().starts_with(r"D:\") {
                None
            } else {
                Some(8 * 1024 * 1024 * 1024)
            }
        };
        assert_eq!(probe_disk(&dests, one_failed), (8 * 1024 * 1024 * 1024, true));
        let all_failed = |_: &Path| None;
        assert_eq!(probe_disk(&dests, all_failed), (0, false));
    }

    #[test]
    fn startup_dispatch_is_silent_on_ready_and_skips_helper_modes() {
        let ready = Facts::supported();
        assert_eq!(startup_action(&[], Some(&ready)), None);
        let mut blocked = Facts::supported();
        blocked.s_mode = true;
        assert_eq!(startup_action(&[], Some(&blocked)), Some(Code::SMode));
        for flag in [
            "--headless-test",
            "--self-test",
            "--finish-update",
            "--repair-home-access",
        ] {
            let args = vec![flag.to_string()];
            assert_eq!(startup_action(&args, Some(&blocked)), None, "{flag}");
        }
        let mut low_first = Facts::supported();
        low_first.free_disk_bytes = 0;
        assert_eq!(startup_action(&[], Some(&low_first)), Some(Code::LowDisk));
        low_first.first_run = false;
        assert_eq!(startup_action(&[], Some(&low_first)), None);
    }

    #[test]
    fn a_leftover_pid_probe_file_does_not_block_and_the_probe_is_cleaned_up() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("heffy-preflight-{}-{stamp}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let old = root.join(format!(".preflight-{}", std::process::id()));
        std::fs::write(&old, b"leftover").unwrap();
        assert!(data_dir_writable_in(&root));
        let names: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![old.file_name().unwrap().to_string_lossy().into_owned()]);
        let blocker_file = root.join("not-a-dir");
        std::fs::write(&blocker_file, b"file").unwrap();
        assert!(
            !data_dir_writable_in(&blocker_file),
            "a regular file is not a writable data folder"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn webview2_version_must_be_well_formed_and_not_a_stale_placeholder() {
        for good in ["120.0.2210.91", "1.2.3", "131.0.2903.112"] {
            assert!(valid_webview2_version(good), "{good}");
        }
        for bad in [
            "",
            "0.0.0.0",
            "0.0.1.0",
            "garbage",
            "120",
            "120.0",
            "120.x.0.0",
            "1.2.3.4.5",
            "-1.2.3.4",
        ] {
            assert!(!valid_webview2_version(bad), "{bad}");
        }
        assert!(valid_webview2_version(" 120.0.2210.91 "));
    }

    #[test]
    fn upgrade_outcomes_use_the_shared_codes() {
        assert_eq!(upgrade_outcome(1602, false), Some(Code::UacDeclined));
        assert_eq!(upgrade_outcome(0, true), Some(Code::OldVersionBlocksUpgrade));
        assert_eq!(upgrade_outcome(1603, false), None);
    }
}
