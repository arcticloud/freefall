//! `freefall-app`: Freefall for Windows as a desktop app. A tray icon, a
//! panel (WebView2), hold-to-talk voice, the companion overlay and the brain
//! it starts and keeps. The CLI client `freefall-windows` stays for scripts.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod audio;
mod autostart;
mod brainhost;
mod contracts;
mod controller;
mod desk;
mod history;
mod hotkeys;
mod keys;
mod overlay;
mod owner;
mod protect;
mod seal;
mod settings;
mod ui;

/// Before anything else runs: DLLs load only from System32 and the app's
/// own folder (never the current folder or PATH), and WebView2 takes
/// nothing from the environment (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`
/// could open a debugging port that drives the panel,
/// `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` could load another browser).
fn harden() {
    #[cfg(windows)]
    {
        use windows::Win32::System::LibraryLoader::{
            LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
        };
        // SAFETY: a process-wide loader setting, made before other threads start.
        unsafe {
            let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_APPLICATION_DIR);
        }
    }
    let names: Vec<std::ffi::OsString> =
        std::env::vars_os().map(|(k, _)| k).filter(|k| is_webview2_env(&k.to_string_lossy())).collect();
    for k in names {
        // SAFETY: main's first call; no other thread exists yet to read the
        // environment.
        unsafe { std::env::remove_var(&k) };
    }
}

/// `WEBVIEW2_*` and `COREWEBVIEW2_*`, in any case (Windows names are).
fn is_webview2_env(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.starts_with("WEBVIEW2_") || n.starts_with("COREWEBVIEW2_")
}

fn main() {
    harden();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        // Developer tools: debug builds only (U3-1).
        Some(a @ ("--overlay-demo" | "--ui-demo" | "--mic-test")) if !cfg!(debug_assertions) => Err(format!("{a} is in debug builds only")),
        // Cycles every overlay state on every monitor; Esc twice or 30 s ends it.
        Some("--overlay-demo") => overlay::demo(),
        // The panel with a canned AppView, no brain.
        Some("--ui-demo") => ui::demo(),
        // 3 s from the default microphone, prints chunk count and level.
        Some("--mic-test") => audio::mic_test(),
        _ => controller::run(&args),
    };
    if let Err(e) = result {
        ui::fatal(&e);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod harden_tests {
    #[test]
    fn webview2_variables_are_dropped() {
        for n in [
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "webview2_browser_executable_folder",
            "WEBVIEW2_USER_DATA_FOLDER",
            "WEBVIEW2_RELEASE_CHANNEL_PREFERENCE",
            "WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER",
            "COREWEBVIEW2_X",
        ] {
            assert!(super::is_webview2_env(n), "{n}");
        }
        for n in ["PATH", "LOCALAPPDATA", "FREEFALL_DEVTOOLS", "MY_WEBVIEW2_NOTE"] {
            assert!(!super::is_webview2_env(n), "{n}");
        }
    }
}
