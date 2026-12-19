//! Installer/first-run preflight: the stable reason codes shared with the
//! doctor (`src/heffy/preflight_codes.py`).
//!
//! When Heffy cannot run on a PC, the person sees one plain sentence that
//! says what is wrong and one action to fix it, never a raw installer number
//! or API error. The same codes are a plain-word compatibility line in
//! `heffy-cli doctor`; `tests/test_preflight_codes.py` parses this file and
//! fails if the two lists drift apart.
//!
//! Every check takes a `Facts` value, so the whole table is tested offline
//! with a fake environment and without reading this PC's files or registry.
//! Only `inspect_app()` reads live values, and only for the codes that can
//! stop the desktop app at start-up. `heffy_running_blocks_upgrade`,
//! `old_version_blocks_upgrade` and `uac_declined` are installer/upgrade
//! conditions; the app does not fail on them (a second launch opens the
//! running app's panel, and an upgrade is the installer's job).
#![allow(dead_code)]

/// Minimum Windows build: Windows 10 (1507), build 10240. Windows 11 also
/// reports major version 10 with a build of 22000 or later.
pub const MIN_WINDOWS_BUILD: u32 = 10_240;
/// Minimum free disk space in bytes: 2 GB on the drive Heffy uses.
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
        Code::LowDisk => ("This PC does not have enough free disk space to set up Heffy.", "Free at least 2 GB of space on the C: drive, then start Heffy again."),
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
    pub webview2_installed: bool,
    pub heffy_running: bool,
    pub old_version_blocks_upgrade: bool,
    pub can_write_data_dir: bool,
    pub uac_declined: bool,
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
            webview2_installed: true,
            heffy_running: false,
            old_version_blocks_upgrade: false,
            can_write_data_dir: true,
            uac_declined: false,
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
    if facts.free_disk_bytes < MIN_FREE_DISK_BYTES {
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

/// Runs at the start of the desktop app. On a ready PC it does nothing at
/// all: no window, no question, no extra click. Otherwise it shows one plain
/// sentence and one action, then ends the process. Headless/self-test runs
/// and the update hand-off do not open the windows and skip the gate.
pub fn startup_gate(args: &[String]) {
    if args.iter().any(|a| {
        matches!(a.as_str(), "--headless-test" | "--self-test")
            || a == crate::update::FINISH_FLAG
            || a == "--repair-home-access"
    }) {
        return;
    }
    if let Some(facts) = inspect_app()
        && let Some(code) = blocker(&facts)
    {
        crate::ui::fatal(&plain(code));
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn inspect_app() -> Option<Facts> {
    Some(Facts {
        windows_major: windows_version().0,
        windows_build: windows_version().1,
        arch: arch_from_env(
            std::env::var("PROCESSOR_ARCHITECTURE").ok().as_deref(),
            std::env::var("PROCESSOR_ARCHITEW6432").ok().as_deref(),
        ),
        s_mode: s_mode_enabled(),
        free_disk_bytes: free_disk_bytes(),
        webview2_installed: webview2_installed(),
        // A second launch opens the running app's panel instead of failing;
        // these three are installer/upgrade conditions.
        heffy_running: false,
        old_version_blocks_upgrade: false,
        can_write_data_dir: data_dir_writable(),
        uac_declined: false,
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

#[cfg(windows)]
fn free_disk_bytes() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            available: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }
    let root = std::env::var_os("SystemDrive")
        .map(|d| format!("{}\\", d.to_string_lossy()))
        .unwrap_or_else(|| "C:\\".into());
    let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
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
    if ok != 0 { available } else { 0 }
}

#[cfg(windows)]
fn read_reg_string(root: windows::Win32::System::Registry::HKEY, key_path: &str, value_name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::HSTRING;

    let key = HSTRING::from(key_path);
    let name = HSTRING::from(value_name);
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            root,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as _),
            Some(&mut size),
        )
    };
    if r.is_ok() {
        let n = (size as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..n]))
    } else {
        None
    }
}

#[cfg(windows)]
fn webview2_installed() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    const CLIENT: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    let places = [
        (
            HKEY_LOCAL_MACHINE,
            format!(r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{CLIENT}"),
        ),
        (
            HKEY_LOCAL_MACHINE,
            format!(r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{CLIENT}"),
        ),
        (
            HKEY_CURRENT_USER,
            format!(r"Software\Microsoft\EdgeUpdate\Clients\{CLIENT}"),
        ),
    ];
    places.iter().any(|(root, path)| {
        read_reg_string(*root, path, "pv")
            .map(|v| {
                let v = v.trim();
                !v.is_empty() && v != "0.0.0.0"
            })
            .unwrap_or(false)
    })
}

/// Whether the app's own data folder can be written to. The probe file is
/// removed at once and holds no data.
fn data_dir_writable() -> bool {
    let dir = crate::settings::data_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".preflight-{}", std::process::id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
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
}
