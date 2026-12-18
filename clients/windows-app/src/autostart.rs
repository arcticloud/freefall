//! "Open Heffy when I sign in" (Settings > General): a value named
//! `Heffy` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! holding the quoted path of this exe, for the signed-in user only. Off
//! removes the value. The installer sets it by default on a new install and
//! removes it on a full uninstall (`Heffy.wxs`, RemoveRunValue), so keep the
//! name in step with it.
//!
//! The installer also keeps its chosen value in
//! `HKCU\Software\Heffy\Installer\StartWithWindows` ("1" or "0"), so an
//! upgrade shows the same choice and the app starts with the choice the
//! person made in the installer. Turning the setting on or off in Heffy
//! updates that value too, so the next upgrade keeps the app's choice.

use std::path::Path;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "Heffy";
/// Written by the installer and by [`apply`], read by [`installed_choice`].
pub const INSTALL_KEY: &str = r"Software\Heffy\Installer";
pub const INSTALL_CHOICE_VALUE: &str = "StartWithWindows";
/// Written by each installer run; the app seals the value it has consumed.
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
fn read_install_string(name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::HSTRING;

    let key = HSTRING::from(INSTALL_KEY);
    let name = HSTRING::from(name);
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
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

/// The installer's choice and the stamp of the install run that wrote it.
#[cfg(windows)]
pub fn installed_transfer() -> Option<(bool, Option<String>)> {
    let choice = parse_choice(&read_install_string(INSTALL_CHOICE_VALUE)?)?;
    Some((choice, read_install_string(INSTALL_STAMP_VALUE)))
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
pub fn installed_choice() -> Option<bool> {
    None
}

/// Whether this marker value is a fresh installer handoff rather than a
/// later edit of the unprotected key. The first start (no sealed copy) takes
/// it as initial setup. Once a copy is sealed, only a new installer stamp
/// (a protected one-time transfer) can change the choice; a marker value with
/// the already consumed stamp or with no stamp is ignored.
pub fn installer_choice_is_fresh(
    had_protected_copy: bool,
    stored_stamp: Option<&str>,
    marker_stamp: Option<&str>,
) -> bool {
    if !had_protected_copy {
        return true;
    }
    match (stored_stamp, marker_stamp) {
        (stored, Some(marker)) => stored != Some(marker),
        (_, None) => false,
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
    fn only_a_first_install_or_a_new_installer_stamp_may_change_the_sealed_choice() {
        // First setup (no protected copy) takes the installer's answer even
        // with no stamp from an older MSI.
        assert!(installer_choice_is_fresh(false, None, None));
        assert!(installer_choice_is_fresh(false, Some("A"), Some("A")));
        // After sealing, an arbitrary 0/1 in HKCU with the same stamp or no
        // stamp at all changes nothing.
        assert!(!installer_choice_is_fresh(true, Some("A"), Some("A")));
        assert!(!installer_choice_is_fresh(true, Some("A"), None));
        assert!(!installer_choice_is_fresh(true, None, None));
        // A new install run writes a new stamp: a one-time transfer.
        assert!(installer_choice_is_fresh(true, Some("A"), Some("B")));
        assert!(installer_choice_is_fresh(true, None, Some("B")));
    }
}
