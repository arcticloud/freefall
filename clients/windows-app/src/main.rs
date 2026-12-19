//! `heffy-app`: Heffy for Windows as a desktop app. A tray icon, a
//! panel (WebView2), hold-to-talk voice, the companion overlay and the brain
//! it starts and keeps. The CLI client `heffy-windows` stays for scripts.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod audio;
mod companion;
mod autostart;
mod brainhost;
mod contracts;
mod controller;
mod desk;
mod history;
mod home_acl;
mod hotkeys;
mod keys;
mod overlay;
mod owner;
mod preflight;
mod protect;
mod seal;
mod settings;
mod ui;
mod update;

/// Before anything else runs: DLLs load only from System32 (never the
/// current folder, PATH or the app's own folder), the current folder is
/// System32, and WebView2 takes
/// nothing from the environment (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`
/// could open a debugging port that drives the panel,
/// `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` could load another browser).
fn harden() {
    // The current folder is System32 (S2): ShellExecuteEx and a bare program
    // name look there first, never in the folder Heffy was started from.
    // DLLs load from System32 only (S4b): WebView2Loader is linked in, so
    // the app's own folder is not needed either.
    #[cfg(windows)]
    if let Err(e) = heffy_windows::win::harden_process() {
        ui::fatal(&e);
        std::process::exit(1);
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

/// `--script FILE` and `--out FILE`, and every path after
/// `--companion-sheet` (not its `--` options), made absolute against the folder the app was started
/// in, before [`harden`] moves the current folder to System32.
fn absolute_file_args(args: Vec<String>, cwd: Option<&std::path::Path>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut file_next = false;
    let sheet = args.first().is_some_and(|a| a == "--companion-sheet");
    for (i, a) in args.into_iter().enumerate() {
        let path = std::path::Path::new(&a);
        if (file_next || (sheet && i > 0 && !a.starts_with("--")))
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
    #[cfg(windows)]
    if args.first().is_some_and(|arg| arg == home_acl::REPAIR_FLAG) {
        // The elevated helper never starts the app, opens its settings or
        // receives a path from the caller. The parent reports the result.
        std::process::exit(if args.len() == 1 && home_acl::repair().is_ok() { 0 } else { 1 });
    }
    if let Err(e) = home_acl::require_normal_user() {
        ui::fatal(&e);
        std::process::exit(1);
    }
    preflight::startup_gate(&args);
    let result = match args.first().map(String::as_str) {
        // Developer tools: debug builds only (U3-1).
        Some(a @ ("--overlay-demo" | "--ui-demo" | "--mic-test" | "--companion-sheet")) if !cfg!(debug_assertions) => Err(format!("{a} is in debug builds only")),
        // Cycles every overlay state on every monitor; Esc twice or 30 s ends it.
        // The copy of heffy.exe in the updates folder that installs a verified
        // update after the app quit (update::launch). Release builds too.
        Some(update::FINISH_FLAG) => update::finish(args.get(1..).unwrap_or(&[])),
        Some("--overlay-demo") => overlay::demo(),
        Some("--companion-sheet") => overlay::sheet(args.get(1..).unwrap_or(&[])),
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
    /// S11f: the program the checks call the app is the one this crate builds.
    #[test]
    fn the_app_is_built_as_heffy_exe() {
        assert_eq!(env!("CARGO_BIN_NAME"), "heffy");
        let exe = r"C:\Program Files\Heffy\bin\heffy.exe";
        assert!(heffy_windows::winlist::is_own_image(exe, exe));
        assert!(heffy_windows::winlist::same_program(exe, exe));
    }

    #[test]
    fn file_arguments_keep_pointing_where_they_did() {
        let s = |v: &[&str]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let cwd = std::path::Path::new(r"D:\work");
        assert_eq!(
            super::absolute_file_args(
                s(&[
                    "--headless-test",
                    "--script",
                    "t.json",
                    "--out",
                    r"C:\o.json",
                    "--brain",
                    "x"
                ]),
                Some(cwd)
            ),
            s(&[
                "--headless-test",
                "--script",
                r"D:\work\t.json",
                "--out",
                r"C:\o.json",
                "--brain",
                "x"
            ])
        );
        assert_eq!(
            super::absolute_file_args(s(&["--script", "t.json"]), None),
            s(&["--script", "t.json"])
        );
        // The sheet's folder and asset files, all of them.
        assert_eq!(
            super::absolute_file_args(s(&["--companion-sheet", "out", "v2.json", r"C:\m.json"]), Some(cwd)),
            s(&["--companion-sheet", r"D:\work\out", r"D:\work\v2.json", r"C:\m.json"])
        );
        assert_eq!(
            super::absolute_file_args(s(&["--companion-sheet", "out", "--pills"]), Some(cwd)),
            s(&["--companion-sheet", r"D:\work\out", "--pills"])
        );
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
        for n in ["PATH", "LOCALAPPDATA", "HEFFY_DEVTOOLS", "MY_WEBVIEW2_NOTE"] {
            assert!(!super::is_webview2_env(n), "{n}");
        }
    }
}
