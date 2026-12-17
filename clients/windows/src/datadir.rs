//! Heffy's own data folders (S14c): `%APPDATA%\Heffy` (settings.json) and
//! `%LOCALAPPDATA%\Heffy` (history, memory, logs, the WebView2 profile),
//! and the Freefall names an older version used. The agent never opens
//! them (`open` refuses), and a window whose title is one of them (File
//! Explorer showing the folder, a terminal in it) is treated like
//! Freefall's own windows: no click, key or focus goes there. The settings
//! seal in the app catches an edit that comes another way.

/// The folder names under `%APPDATA%` and `%LOCALAPPDATA%`.
pub const NAMES: [&str; 2] = ["Heffy", "Freefall"];

/// `open` of one of the folders, or of anything inside one.
pub const REFUSED: &str = "open_failed: Heffy does not open its own data folder";

/// Lower case, backslashes, no `\\?\` prefix, no trailing backslash.
fn norm(p: &str) -> String {
    let p = p.trim().replace('/', "\\").to_lowercase();
    let p = p.strip_prefix(r"\\?\").unwrap_or(&p).to_string();
    p.trim_end_matches('\\').to_string()
}

/// The folders for these values of `%APPDATA%` and `%LOCALAPPDATA%`.
pub fn dirs_from(appdata: Option<&str>, local: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for base in [appdata, local].into_iter().flatten() {
        let base = norm(base);
        if base.is_empty() {
            continue;
        }
        for name in NAMES {
            out.push(format!("{base}\\{}", name.to_lowercase()));
        }
    }
    out
}

/// The folders for this user (read once per process).
pub fn dirs() -> Vec<String> {
    static DIRS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    DIRS.get_or_init(read_dirs).clone()
}

fn read_dirs() -> Vec<String> {
    let var = |k: &str| std::env::var(k).ok();
    let mut d = dirs_from(var("APPDATA").as_deref(), var("LOCALAPPDATA").as_deref());
    // The same folders through links resolved (a junction to AppData).
    let real: Vec<String> = d
        .iter()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .map(|p| norm(&p.to_string_lossy()))
        .collect();
    for r in real {
        if !d.contains(&r) {
            d.push(r);
        }
    }
    d
}

/// `path` is one of `dirs` or inside one.
pub fn is_within(path: &str, dirs: &[String]) -> bool {
    let p = norm(path);
    !p.is_empty() && dirs.iter().any(|d| p == *d || p.starts_with(&format!("{d}\\")))
}

/// `path` (as written, and with links resolved) is a data folder of this
/// user's Heffy or inside one.
pub fn is_data_path(path: &str) -> bool {
    let d = dirs();
    is_within(path, &d)
        || std::fs::canonicalize(path).is_ok_and(|real| is_within(&real.to_string_lossy(), &d))
}

/// A window title that shows one of the folders: the folder's name alone
/// or as File Explorer names its window ("Heffy - File Explorer"), or a
/// title that contains a folder's full path (Explorer with full paths in
/// the title bar, a terminal whose prompt is in it).
pub fn is_data_title(title: &str, dirs: &[String]) -> bool {
    let t = norm(title);
    if t.is_empty() {
        return false;
    }
    let bare = t.strip_suffix(" - file explorer").unwrap_or(&t);
    NAMES.iter().any(|n| bare == n.to_lowercase()) || dirs.iter().any(|d| t.contains(d.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d() -> Vec<String> {
        dirs_from(Some(r"C:\Users\Ann\AppData\Roaming"), Some(r"C:/Users/Ann/AppData/Local/"))
    }

    #[test]
    fn the_data_folders_and_what_is_in_them_are_heffys() {
        let d = d();
        for p in [
            r"C:\Users\Ann\AppData\Roaming\Heffy",
            r"c:\users\ann\appdata\roaming\heffy\",
            r"C:\Users\Ann\AppData\Roaming\Heffy\settings.json",
            r"\\?\C:\Users\Ann\AppData\Local\Heffy\logs",
            r"C:/Users/Ann/AppData/Local/Freefall",
        ] {
            assert!(is_within(p, &d), "{p}");
        }
        for p in [
            r"C:\Users\Ann\AppData\Roaming",
            r"C:\Users\Ann\AppData\Roaming\HeffyNotes",
            r"C:\Users\Ann\Documents\Heffy",
            "",
        ] {
            assert!(!is_within(p, &d), "{p}");
        }
    }

    #[test]
    fn explorer_or_a_terminal_showing_the_folder_is_heffys() {
        let d = d();
        for t in [
            "Heffy",
            "heffy - File Explorer",
            "Freefall",
            r"C:\Users\Ann\AppData\Roaming\Heffy",
            r"PS C:\Users\Ann\AppData\Local\Heffy\logs> ",
        ] {
            assert!(is_data_title(t, &d), "{t}");
        }
        for t in ["Heffy site - Google Chrome", "Downloads - File Explorer", "settings.json - Notepad", ""] {
            assert!(!is_data_title(t, &d), "{t}");
        }
    }
}
