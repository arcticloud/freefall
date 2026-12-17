//! `freefall-app`: Freefall for Windows as a desktop app. A tray icon, a
//! panel (WebView2), hold-to-talk voice, the companion overlay and the brain
//! it starts and keeps. The CLI client `freefall-windows` stays for scripts.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod audio;
mod autostart;
mod brainhost;
mod contracts;
mod controller;
mod history;
mod hotkeys;
mod keys;
mod overlay;
mod owner;
mod settings;
mod ui;

/// Before anything else runs: DLLs load only from System32 and the app's
/// own folder (never the current folder or PATH), and WebView2 takes
/// nothing from the environment (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`
/// could open a debugging port that drives the panel,
/// `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` could load another browser).
fn harden() {
    // The current folder is System32 (S2): ShellExecuteEx and a bare program
    // name look there first, never in the folder Heffy was started from.
    #[cfg(windows)]
    freefall_windows::win::harden_process();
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

/// `--script FILE` and `--out FILE` made absolute against the folder the
/// app was started in, before [`harden`] moves the current folder to
/// System32.
fn absolute_file_args(args: Vec<String>, cwd: Option<&std::path::Path>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut file_next = false;
    for a in args {
        let path = std::path::Path::new(&a);
        if file_next
            && let Some(cwd) = cwd
            && path.is_relative()
        {
            out.push(cwd.join(path).to_string_lossy().into_owned());
        } else {
            out.push(a.clone());
        }
        file_next = matches!(a.as_str(), "--script" | "--out");
    }
    out
}

fn main() {
    let started_in = std::env::current_dir().ok();
    harden();
    let args = absolute_file_args(std::env::args().skip(1).collect(), started_in.as_deref());
    let result = match args.first().map(String::as_str) {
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
    fn file_arguments_keep_pointing_where_they_did() {
        let s = |v: &[&str]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let cwd = std::path::Path::new(r"D:\work");
        assert_eq!(
            super::absolute_file_args(
                s(&["--headless-test", "--script", "t.json", "--out", r"C:\o.json", "--brain", "x"]),
                Some(cwd)
            ),
            s(&["--headless-test", "--script", r"D:\work\t.json", "--out", r"C:\o.json", "--brain", "x"])
        );
        assert_eq!(super::absolute_file_args(s(&["--script", "t.json"]), None), s(&["--script", "t.json"]));
    }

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
