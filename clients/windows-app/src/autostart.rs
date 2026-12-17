//! "Open Freefall when I sign in" (Settings > General): a value named
//! `Freefall` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! holding the quoted path of this exe, for the signed-in user only. Off
//! removes the value. The installer never sets it, and an uninstall removes
//! it (`Freefall.wxs`, RemoveRunValue), so keep the name in step with it.

use std::path::Path;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "Freefall";

/// What the Run value holds: the exe, quoted, no arguments.
pub fn command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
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
        let exe = std::env::current_exe().map_err(|e| format!("Open Freefall when I sign in: {e}"))?;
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
                "Could not turn on Open Freefall when I sign in (error {})",
                r.0
            ));
        }
    } else {
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, &name) };
        if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
            return Err(format!(
                "Could not turn off Open Freefall when I sign in (error {})",
                r.0
            ));
        }
    }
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
            command(Path::new(r"C:\Program Files\Freefall\bin\freefall-app.exe")),
            r#""C:\Program Files\Freefall\bin\freefall-app.exe""#
        );
        assert_eq!(VALUE_NAME, "Freefall");
    }
}
