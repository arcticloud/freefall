//! "Open Heffy when I sign in" (Settings > General): a value named
//! `Heffy` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! holding the quoted path of this exe, for the signed-in user only. Off
//! removes the value. The installer sets it by default on a new install and
//! removes it on a full uninstall (`Heffy.wxs`, RemoveRunValue), so keep the
//! name in step with it.
//!
//! The installer also keeps its chosen value in
//! `HKCU\Software\Heffy\Installer\StartWithWindows` ("1" or "0"), so an
//! upgrade shows the same choice. Turning the setting on or off in Heffy
//! updates that value too, so the next upgrade keeps the app's choice.
//!
//! HKCU is writable by any program running as the person, so after the first
//! sealed copy it is not a trust boundary for changing `launch_at_login`.
//! The elevated installer writes its choice together with a unique per-run
//! stamp to `HKLM\Software\Heffy\Installer`; the app seals the stamp it
//! consumed in Credential Manager and accepts a post-setup change only when
//! that machine-wide stamp differs. A later edit of any HKCU value is ignored.

use std::path::Path;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "Heffy";
/// HKCU marker written by the installer and by [`apply`], read for the
/// installer's upgrade page and as first-setup fallback for an older MSI.
pub const INSTALL_KEY: &str = r"Software\Heffy\Installer";
/// HKLM trust boundary written by the non-impersonated (SYSTEM) installer
/// actions. A normal-user process may read it but cannot change it.
pub const INSTALL_MACHINE_KEY: &str = r"Software\Heffy\Installer";
pub const INSTALL_CHOICE_VALUE: &str = "StartWithWindows";
/// Written by each installer run (ProductCode + Date + Time); the app seals
/// the value it has consumed in its protected copy.
pub const INSTALL_STAMP_VALUE: &str = "ChoiceStamp";

/// What the Run value holds: the exe, quoted, no arguments.
pub fn command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

fn parse_choice(text: &str) -> Option<bool> {
    match text.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

#[cfg(windows)]
fn read_install_string(
    root: windows::Win32::System::Registry::HKEY,
    key_path: &str,
    name: &str,
) -> Option<String> {
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::HSTRING;

    let key = HSTRING::from(key_path);
    let name = HSTRING::from(name);
    let mut buf = [0u16; 256];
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

/// The unprotected HKCU marker and legacy stamp, if any.
#[cfg(windows)]
pub fn installed_transfer() -> Option<(bool, Option<String>)> {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    let choice = parse_choice(&read_install_string(HKEY_CURRENT_USER, INSTALL_KEY, INSTALL_CHOICE_VALUE)?)?;
    Some((choice, read_install_string(HKEY_CURRENT_USER, INSTALL_KEY, INSTALL_STAMP_VALUE)))
}

/// The installer's trusted choice and per-run stamp from HKLM.
#[cfg(windows)]
pub fn installed_machine_transfer() -> Option<(bool, String)> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let choice = parse_choice(&read_install_string(
        HKEY_LOCAL_MACHINE,
        INSTALL_MACHINE_KEY,
        INSTALL_CHOICE_VALUE,
    )?)?;
    let stamp = read_install_string(HKEY_LOCAL_MACHINE, INSTALL_MACHINE_KEY, INSTALL_STAMP_VALUE)?;
    let stamp = stamp.trim();
    (!stamp.is_empty()).then(|| (choice, stamp.to_string()))
}

/// The sign-in choice the installer last wrote for this user, if any.
#[cfg(windows)]
pub fn installed_choice() -> Option<bool> {
    installed_transfer().map(|(on, _)| on)
}

#[cfg(not(windows))]
pub fn installed_transfer() -> Option<(bool, Option<String>)> {
    None
}

#[cfg(not(windows))]
pub fn installed_machine_transfer() -> Option<(bool, String)> {
    None
}

#[cfg(not(windows))]
pub fn installed_choice() -> Option<bool> {
    None
}

/// First setup: prefer the trusted HKLM installer handoff (with its per-run
/// stamp), and fall back to the old HKCU marker so an MSI without the machine
/// pair still gives task E the installer's answer once.
pub fn setup_choice() -> Option<(bool, Option<String>)> {
    if let Some((on, stamp)) = installed_machine_transfer() {
        return Some((on, Some(stamp)));
    }
    installed_transfer()
}

/// The only installer choice allowed to change the protected settings after
/// the first sealed copy: the trusted HKLM choice paired with a new per-run
/// stamp. Once that stamp is sealed, arbitrary HKCU edits (choice or stamp)
/// are ignored. Without HKLM (older MSI), HKCU is read only when no protected
/// copy exists yet.
pub fn trusted_installer_transfer(
    had_protected_copy: bool,
    stored_stamp: Option<&str>,
    machine: Option<(bool, &str)>,
    legacy_choice: Option<bool>,
) -> Option<(bool, Option<String>)> {
    match machine {
        Some((on, stamp)) => {
            if !had_protected_copy || stored_stamp != Some(stamp) {
                Some((on, Some(stamp.to_string())))
            } else {
                None
            }
        }
        None if !had_protected_copy => legacy_choice.map(|on| (on, None)),
        None => None,
    }
}

/// Keeps the installer's own record in step with the app's setting.
#[cfg(windows)]
fn remember_choice(on: bool) {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    use windows::core::HSTRING;

    let key = HSTRING::from(INSTALL_KEY);
    let name = HSTRING::from(INSTALL_CHOICE_VALUE);
    let text = if on { "1" } else { "0" };
    let data: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // Best effort: the Run value is what turns the setting on or off.
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        );
    }
}

/// Sets or removes the Run value for this exe.
#[cfg(windows)]
pub fn apply(on: bool) -> Result<(), String> {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
    use windows::core::HSTRING;

    let key = HSTRING::from(RUN_KEY);
    let name = HSTRING::from(VALUE_NAME);
    if on {
        let exe = std::env::current_exe().map_err(|e| format!("Open Heffy when I sign in: {e}"))?;
        let data: Vec<u16> = command(&exe).encode_utf16().chain(std::iter::once(0)).collect();
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &key,
                &name,
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                (data.len() * 2) as u32,
            )
        };
        if r != ERROR_SUCCESS {
            return Err(format!(
                "Could not turn on Open Heffy when I sign in (error {})",
                r.0
            ));
        }
    } else {
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, &name) };
        if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
            return Err(format!(
                "Could not turn off Open Heffy when I sign in (error {})",
                r.0
            ));
        }
    }
    remember_choice(on);
    Ok(())
}

#[cfg(not(windows))]
pub fn apply(_on: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_run_value_is_the_quoted_exe() {
        assert_eq!(
            command(Path::new(r"C:\Program Files\Heffy\bin\heffy.exe")),
            r#""C:\Program Files\Heffy\bin\heffy.exe""#
        );
        assert_eq!(VALUE_NAME, "Heffy");
        assert_eq!(INSTALL_KEY, r"Software\Heffy\Installer");
        assert_eq!(INSTALL_MACHINE_KEY, r"Software\Heffy\Installer");
        assert_eq!(INSTALL_CHOICE_VALUE, "StartWithWindows");
        assert_eq!(INSTALL_STAMP_VALUE, "ChoiceStamp");
    }

    #[test]
    fn the_installer_choice_reads_only_bits() {
        assert_eq!(parse_choice("1"), Some(true));
        assert_eq!(parse_choice("0"), Some(false));
        assert_eq!(parse_choice(" yes "), None);
        assert_eq!(parse_choice(""), None);
    }

    #[test]
    fn only_a_first_install_or_a_new_trusted_installer_run_may_change_the_sealed_choice() {
        // First setup (no protected copy) takes the trusted machine pair.
        assert_eq!(
            trusted_installer_transfer(false, None, Some((true, "run1")), Some(false)),
            Some((true, Some("run1".into())))
        );
        // An older MSI without HKLM still gives first setup its HKCU answer.
        assert_eq!(
            trusted_installer_transfer(false, None, None, Some(false)),
            Some((false, None))
        );
        // Once sealed with run1, any HKCU values are ignored while HKLM still
        // has run1, even if the HKCU marker and HKCU stamp were forged.
        assert_eq!(trusted_installer_transfer(true, Some("run1"), Some((false, "run1")), Some(true)), None);
        // A later run of the installer (including a repair of the same
        // package) writes a new HKLM stamp and transfers its choice once.
        assert_eq!(
            trusted_installer_transfer(true, Some("run1"), Some((false, "run2")), Some(true)),
            Some((false, Some("run2".into())))
        );
        // An old protected copy with no stamp accepts the first trusted pair.
        assert_eq!(
            trusted_installer_transfer(true, None, Some((true, "run1")), Some(false)),
            Some((true, Some("run1".into())))
        );
        // Without HKLM and with a sealed copy, the HKCU marker is ignored.
        assert_eq!(trusted_installer_transfer(true, Some("run1"), None, Some(false)), None);
        assert_eq!(trusted_installer_transfer(true, None, None, Some(true)), None);
    }
}
