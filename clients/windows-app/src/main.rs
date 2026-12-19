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
fn harden() -> Result<(), String> {
    // The current folder is System32 (S2): ShellExecuteEx and a bare program
    // name look there first, never in the folder Heffy was started from.
    // DLLs load from System32 only (S4b): WebView2Loader is linked in, so
    // the app's own folder is not needed either.
    #[cfg(windows)]
    heffy_windows::win::harden_process()?;
    let names: Vec<std::ffi::OsString> =
        std::env::vars_os().map(|(k, _)| k).filter(|k| is_webview2_env(&k.to_string_lossy())).collect();
    for k in names {
        // SAFETY: main's first call; no other thread exists yet to read the
        // environment.
        unsafe { std::env::remove_var(&k) };
    }
    Ok(())
}

/// Exit code of a helper or CLI start that failed (one log line, no dialog).
pub const EXIT_FAILED: i32 = 1;
/// Exit code of a helper or CLI start that refuses to run with administrator rights.
pub const EXIT_ELEVATED: i32 = 3;

/// What kind of start this is: only the interactive GUI start may show a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartKind {
    /// The person opened Heffy (Start menu, shortcut, sign-in entry).
    InteractiveGui,
    /// `--repair-home-access`: the elevated folder-permission helper.
    Repair,
    /// `--finish-update ...`: heffy-handoff, the update waiter the app starts.
    Handoff,
    /// Any other flag (`--self-test`, `--headless-test`, `--ui-demo`, ...): a CLI path.
    Subcommand,
}

/// How a failed or elevated start reports its problem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    /// Write one line to the log and exit with this code; never a dialog.
    Log(i32),
    /// Only the interactive GUI start: the message box (and only when the
    /// silent unelevated relaunch also failed, or the app itself cannot start).
    Dialog,
}

/// What an elevated interactive GUI start does: relaunch itself first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElevatedStep {
    /// The unelevated copy started: this elevated copy exits with this code, silently.
    Exit(i32),
    /// The relaunch failed: the existing message is shown, then it exits.
    ShowMessage,
}

/// Which start `args` is. Only `--brain URL`, `--no-brain` and `--fake`
/// belong to the interactive GUI (debug builds); the repair helper and the
/// update waiter are recognised by their first argument.
pub fn start_kind(args: &[String]) -> StartKind {
    match args.first().map(String::as_str) {
        Some(home_acl::REPAIR_FLAG) => return StartKind::Repair,
        Some(update::FINISH_FLAG) => return StartKind::Handoff,
        _ => {}
    }
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--brain" => {
                if it.next().is_none() {
                    return StartKind::Subcommand;
                }
            }
            "--no-brain" | "--fake" => {}
            _ => return StartKind::Subcommand,
        }
    }
    StartKind::InteractiveGui
}

/// How a start that is not a normal GUI run reports a failure: one log line
/// and a code for every helper or CLI path; a dialog only for the GUI.
pub fn failure_report(kind: StartKind, elevated: bool) -> Report {
    if kind == StartKind::InteractiveGui {
        return Report::Dialog;
    }
    if elevated {
        Report::Log(EXIT_ELEVATED)
    } else {
        Report::Log(EXIT_FAILED)
    }
}

/// An elevated start: `None` means the interactive GUI (relaunch unelevated
/// first, silently); a helper or CLI path logs one line and exits.
pub fn elevated_report(kind: StartKind) -> Option<Report> {
    (kind != StartKind::InteractiveGui).then_some(Report::Log(EXIT_ELEVATED))
}

/// After the unelevated relaunch was tried: the elevated copy exits silently
/// on success and shows the existing message only when the relaunch failed.
pub fn after_relaunch(relaunch: Result<(), String>) -> ElevatedStep {
    match relaunch {
        Ok(()) => ElevatedStep::Exit(0),
        Err(_) => ElevatedStep::ShowMessage,
    }
}

/// One line in the app log (and on stderr when there is a console); helpers
/// and CLI paths use this instead of a dialog.
fn log_start_line(message: &str) {
    let path = controller::applog::default_path();
    controller::applog::init(&path);
    controller::applog::log(message);
    eprintln!("heffy: {message}");
}

/// Reports a failed start as `report` says: a log line and a code, or the
/// message box for the interactive GUI. Returns the exit code.
fn finish_failure(message: &str, report: Report) -> i32 {
    match report {
        Report::Dialog => {
            ui::fatal(message);
            EXIT_FAILED
        }
        Report::Log(code) => {
            // The log line for a successful silent exit is not written; a
            // non-zero code always leaves one line.
            if code != 0 {
                log_start_line(message);
            }
            code
        }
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
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let kind = start_kind(&raw);
    if let Err(e) = harden() {
        std::process::exit(finish_failure(&e, failure_report(kind, false)));
    }
    let args = absolute_file_args(raw, started_in.as_deref());
    #[cfg(windows)]
    if kind == StartKind::Repair {
        // The elevated helper never starts the app, opens its settings or
        // receives a path from the caller. The parent reports the result.
        if args.len() == 1 && home_acl::repair().is_ok() {
            std::process::exit(0);
        }
        std::process::exit(finish_failure(
            "The Heffy folder permission repair failed.",
            failure_report(kind, false),
        ));
    }
    #[cfg(windows)]
    let elevated = match home_acl::is_elevated() {
        Ok(e) => e,
        Err(e) => {
            let message = format!("Heffy could not check its Windows permissions. {e}");
            std::process::exit(finish_failure(&message, failure_report(kind, false)));
        }
    };
    #[cfg(not(windows))]
    let elevated = false;
    if elevated {
        if let Some(report) = elevated_report(kind) {
            std::process::exit(finish_failure(&home_acl::ADMIN_MESSAGE, report));
        }
        // The interactive GUI started as administrator: start it again with
        // the person's usual (unelevated) token and leave without a word.
        // Only when that relaunch fails is the existing message shown.
        if let ElevatedStep::Exit(code) = after_relaunch(home_acl::relaunch_unelevated()) {
            std::process::exit(code);
        }
        std::process::exit(finish_failure(&home_acl::ADMIN_MESSAGE, Report::Dialog));
    }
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
        std::process::exit(finish_failure(&e, failure_report(kind, false)));
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn only_the_interactive_gui_may_show_a_dialog() {
        assert_eq!(start_kind(&[]), StartKind::InteractiveGui);
        for gui in [
            &["--fake"][..],
            &["--no-brain"],
            &["--brain", "ws://127.0.0.1:8799/v1/session"],
        ] {
            assert_eq!(start_kind(&s(gui)), StartKind::InteractiveGui, "{gui:?}");
            assert_eq!(failure_report(start_kind(&s(gui)), false), Report::Dialog, "{gui:?}");
        }
        assert_eq!(start_kind(&s(&["--repair-home-access"])), StartKind::Repair);
        assert_eq!(
            start_kind(&s(&["--finish-update", "--relaunch", "--wait-pid", "1"])),
            StartKind::Handoff
        );
        for cli in [
            &["--self-test"][..],
            &["--headless-test", "--script", "x.json"],
            &["--ui-demo"],
            &["--overlay-demo"],
            &["--mic-test"],
            &["--companion-sheet"],
            &["--brain"],
            &["unexpected"],
        ] {
            let kind = start_kind(&s(cli));
            assert_ne!(kind, StartKind::InteractiveGui, "{cli:?}");
            assert_eq!(failure_report(kind, false), Report::Log(EXIT_FAILED), "{cli:?}");
            assert_eq!(failure_report(kind, true), Report::Log(EXIT_ELEVATED), "{cli:?}");
        }
        assert_eq!(failure_report(StartKind::Repair, true), Report::Log(EXIT_ELEVATED));
        assert_ne!(EXIT_ELEVATED, EXIT_FAILED);
    }

    #[test]
    fn an_elevated_gui_relaunches_unelevated_first_and_shows_a_message_only_if_that_fails() {
        // The GUI chooses the silent relaunch first; helpers and CLI paths never.
        assert_eq!(elevated_report(StartKind::InteractiveGui), None);
        for kind in [StartKind::Repair, StartKind::Handoff, StartKind::Subcommand] {
            assert_eq!(elevated_report(kind), Some(Report::Log(EXIT_ELEVATED)), "{kind:?}");
        }
        assert_eq!(after_relaunch(Ok(())), ElevatedStep::Exit(0));
        assert_eq!(after_relaunch(Err("no explorer".into())), ElevatedStep::ShowMessage);
    }

    #[test]
    fn no_helper_or_cli_entry_point_can_reach_a_message_box() {
        // The one message box is ui::fatal (ui/win.rs); no helper, waiter,
        // brain host or CLI entry point contains or reaches one.
        let box_call = concat!("Message", "Box");
        for (name, source) in [
            ("main.rs", include_str!("main.rs")),
            ("home_acl.rs", include_str!("home_acl.rs")),
            ("update/mod.rs", include_str!("update/mod.rs")),
            ("brainhost.rs", include_str!("brainhost.rs")),
            ("clients/windows/src/main.rs", include_str!("../../windows/src/main.rs")),
            ("clients/windows/src/lib.rs", include_str!("../../windows/src/lib.rs")),
            (
                "clients/windows/src/agent.rs",
                include_str!("../../windows/src/agent.rs"),
            ),
            (
                "clients/windows/src/brain.rs",
                include_str!("../../windows/src/brain.rs"),
            ),
        ] {
            assert!(!source.contains(box_call), "{name} must not show a message box");
        }
        let win = include_str!("ui/win.rs");
        assert_eq!(win.matches(box_call).count(), 1, "ui::fatal is the only message box");
        // main.rs calls the dialog function only inside finish_failure's Report::Dialog arm.
        // Working-tree line endings vary; compare on one ending.
        let main = include_str!("main.rs").replace("\r\n", "\n");
        let dialog_call = concat!("ui::", "fatal(");
        assert_eq!(main.matches(dialog_call).count(), 1, "one guarded call");
        assert!(main.contains(concat!("Report::Dialog => {\n            ui::", "fatal(message);")));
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
