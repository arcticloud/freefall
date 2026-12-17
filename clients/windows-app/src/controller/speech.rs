//! The speech models on this PC, the port of macOS `SpeechModel.swift`: the
//! brain's own `speech-model status|install|remove <spec>` command (found
//! the way the brain host finds the brain), one at a time on a worker
//! thread, its output lines turned into [`SpeechMsg`]s for the UI thread.
//!
//! Output (`freefall.cli.cmd_speech_model`): status prints `unavailable`
//! (wrong Python) or `needs-runtime` (no local-stt extra), then
//! `<spec> ready|missing` per model; install prints `progress 0.42` lines,
//! then `ready` or `error <why>`; remove prints `missing` or `error <why>`.
//! Cancel kills the download; the partial `*.part` file is deleted here
//! (the CLI only cleans up on SIGTERM, which Windows has not).

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use super::applog::log;
use super::ports::{Internal, Wake, lock};
use crate::brainhost::Launcher;
use crate::contracts::WAKE_MODEL;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// One model the brain can run on this PC.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelInfo {
    pub spec: &'static str,
    pub name: &'static str,
    /// Its folder under the models folder (`local_speech.MODELS[spec].folder`).
    pub folder: &'static str,
    pub size_mb: f64,
    pub note: &'static str,
}

/// The brain's catalog (`src/freefall/audio/local_speech.py`), sizes summed
/// from its file list.
pub const CATALOG: [ModelInfo; 4] = [
    ModelInfo {
        spec: "parakeet:v3",
        name: "Parakeet v3",
        folder: "parakeet-tdt-0.6b-v3-int8",
        size_mb: 670.0,
        note: "Recommended. Accurate and quick, 25 European languages.",
    },
    ModelInfo {
        spec: "canary:180m-flash",
        name: "Canary 180M Flash",
        folder: "canary-180m-flash-mix",
        size_mb: 582.0,
        note: "Fastest, but misses more words. English, French, German or Spanish.",
    },
    ModelInfo {
        spec: "whisper:small",
        name: "Whisper Small",
        folder: "whisper-small-quantized",
        size_mb: 250.0,
        note: "Smallest, 99 languages. Weak on single words.",
    },
    ModelInfo {
        spec: "whisper:turbo",
        name: "Whisper Turbo",
        folder: "whisper-large-v3-turbo-quantized",
        size_mb: 1086.0,
        note: "Accurate, 99 languages. Slow on older PCs; uses up to 4 GB of memory.",
    },
];

pub fn info(spec: &str) -> Option<&'static ModelInfo> {
    CATALOG.iter().find(|m| m.spec == spec)
}

/// The wake word detector's two models (`audio/wake.py` MODELS), fetched by
/// the brain's `wake-model` command under the spec [`WAKE_MODEL`].
pub const WAKE_FOLDERS: [&str; 2] = ["wake-kws-zipformer-zh-en-3m", "wake-zipformer-small-ru"];
pub const WAKE_SIZE_MB: f64 = 61.0;

/// The brain command and arguments for `action` on `spec`.
fn command(action: &'static str, spec: &str) -> Vec<String> {
    if spec == WAKE_MODEL {
        vec!["wake-model".into(), action.into()]
    } else {
        let mut v = vec!["speech-model".to_string(), action.to_string()];
        if !spec.is_empty() {
            v.push(spec.into());
        }
        v
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpeechReq {
    Status,
    Install(String),
    Remove(String),
    /// Stop the running download.
    Cancel,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpeechMsg {
    /// Which models are ready; `problem` when this brain cannot run any.
    Status {
        ready: Vec<String>,
        problem: Option<String>,
    },
    Progress {
        spec: String,
        progress: f64,
    },
    Installed {
        spec: String,
    },
    Removed {
        spec: String,
    },
    Failed {
        spec: String,
        why: String,
    },
    Cancelled {
        spec: String,
    },
    /// The wake word models: on disk, or why this brain cannot listen.
    WakeStatus {
        ready: bool,
        problem: Option<String>,
    },
}

pub trait SpeechPort {
    fn send(&mut self, req: SpeechReq);
}

/// The line for the user when the status says this brain has no local speech.
pub const UNAVAILABLE: &str = "On-device speech needs the brain's Python 3.12 or 3.13. Reinstall Heffy to get it back.";
pub const WAKE_UNAVAILABLE: &str =
    "Listening for the name is not part of this brain. Reinstall Heffy to get it.";
pub const NO_RUNTIME: &str =
    "On-device speech is not part of this brain. The Heffy installer includes it; reinstall Heffy to use it.";

/// What one output line of `speech-model` means.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Unavailable,
    NeedsRuntime,
    Model { spec: String, ready: bool },
    Progress(f64),
    Ready,
    Missing,
    Error(String),
}

pub fn parse_line(line: &str) -> Option<Line> {
    let l = line.trim();
    match l {
        "unavailable" => return Some(Line::Unavailable),
        "needs-runtime" => return Some(Line::NeedsRuntime),
        "ready" => return Some(Line::Ready),
        "missing" => return Some(Line::Missing),
        _ => {}
    }
    if let Some(p) = l.strip_prefix("progress ") {
        return p.trim().parse::<f64>().ok().filter(|p| p.is_finite()).map(|p| Line::Progress(p.clamp(0.0, 1.0)));
    }
    if let Some(why) = l.strip_prefix("error ") {
        return Some(Line::Error(why.trim().to_string()));
    }
    let (spec, state) = l.split_once(' ')?;
    info(spec)?;
    match state {
        "ready" => Some(Line::Model { spec: spec.into(), ready: true }),
        "missing" => Some(Line::Model { spec: spec.into(), ready: false }),
        _ => None,
    }
}

/// `~\.heffy\models`: where the brain and the `speech-model` process
/// keep the models (`local_speech.models_root`, `home.py`; the app's brain
/// moves an older `~\.freefall` there when it starts). Until `.heffy\models`
/// exists, an older build's `~\.freefall\models` (a real folder, not a link)
/// is the one, as for them. Both get no `FREEFALL_*`
/// variable (brainhost's allow list), so `FREEFALL_MODELS_DIR` is not followed
/// here either: the app cleans the folder they use (S24).
pub fn models_root() -> PathBuf {
    models_root_with(|k| std::env::var_os(k))
}

fn models_root_with(env: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let home = env("USERPROFILE").or_else(|| env("HOME")).map(PathBuf::from).unwrap_or_default();
    let root = home.join(".heffy").join("models");
    let old = home.join(".freefall");
    // symlink_metadata: a link or junction is not a directory here.
    let real_dir = std::fs::symlink_metadata(&old).map(|m| m.is_dir()).unwrap_or(false);
    if !root.exists() && real_dir && old.join("models").is_dir() {
        return old.join("models");
    }
    root
}

/// Deletes what a stopped download left (`<file>.<random>.part`).
pub fn remove_partial(spec: &str) -> usize {
    let folders: Vec<&str> = if spec == WAKE_MODEL {
        WAKE_FOLDERS.to_vec()
    } else {
        info(spec).map(|m| vec![m.folder]).unwrap_or_default()
    };
    folders
        .into_iter()
        .filter_map(|f| std::fs::read_dir(models_root().join(f)).ok())
        .flat_map(|dir| dir.flatten())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

/// The real worker: one `speech-model` process at a time.
pub struct SpeechWorker {
    tx: Sender<SpeechReq>,
    running: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<AtomicBool>,
}

impl SpeechWorker {
    pub fn spawn(out: Sender<Internal>, wake: Wake) -> Result<SpeechWorker, String> {
        let (tx, rx) = channel::<SpeechReq>();
        let running: Arc<Mutex<Option<Child>>> = Arc::default();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (run, cancel) = (running.clone(), cancelled.clone());
        std::thread::Builder::new()
            .name("freefall-speech-models".into())
            .spawn(move || {
                let send = |m: SpeechMsg| {
                    if out.send(Internal::Speech(m)).is_ok() {
                        wake();
                    }
                };
                while let Ok(req) = rx.recv() {
                    match req {
                        SpeechReq::Status => {
                            send(status(&run));
                            send(wake_status(&run));
                        }
                        SpeechReq::Install(spec) => {
                            cancel.store(false, Ordering::SeqCst);
                            let m = install(&spec, &run, &cancel, &send);
                            send(m);
                        }
                        SpeechReq::Remove(spec) => send(remove(&spec, &run)),
                        SpeechReq::Cancel => {}
                    }
                }
            })
            .map_err(|e| format!("cannot start the speech model thread: {e}"))?;
        Ok(SpeechWorker {
            tx,
            running,
            cancelled,
        })
    }
}

impl SpeechPort for SpeechWorker {
    fn send(&mut self, req: SpeechReq) {
        if req == SpeechReq::Cancel {
            // Now, from this thread: the worker is busy reading the download.
            self.cancelled.store(true, Ordering::SeqCst);
            if let Some(c) = lock(&self.running).as_mut() {
                let _ = c.kill();
            }
            return;
        }
        let _ = self.tx.send(req);
    }
}

/// The brain's `speech-model <args>` with no console window, inside a
/// kill-on-close job, its stdout piped. Its environment is the brain's
/// allow list without keys (N7).
fn start(args: &[String]) -> Result<(Child, Option<freefall_windows::brain::Job>), String> {
    let exe = std::env::current_exe().unwrap_or_default();
    let launcher = Launcher::find(&exe).ok_or(
        "The brain is missing, so speech models cannot be checked. Reinstall Heffy.",
    )?;
    let mut cmd = Command::new(&launcher.program);
    cmd.args(&launcher.prefix)
        .args(args)
        .env_clear()
        .envs(speech_env(std::env::vars_os()))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(dir) = launcher.program.parent().filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    let _held = launcher.pin()?;
    freefall_windows::brain::spawn_contained(&mut cmd, CREATE_NO_WINDOW)
        .map_err(|e| format!("Could not run the brain ({}): {e}", launcher.program.display()))
}

/// The speech process's environment: the brain's allow list without keys
/// or the owner token (N7), so no model key, proxy or `FREEFALL_*` setting
/// from outside reaches it (S7h), and Python in UTF-8.
fn speech_env(base: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<(OsString, OsString)> {
    crate::brainhost::helper_env(base, &freefall_windows::win::system_dirs())
}

/// Runs `args`, calling `each` per output line. Returns whether it exited 0.
fn run(args: &[String], running: &Mutex<Option<Child>>, mut each: impl FnMut(&str)) -> Result<bool, String> {
    // The job kills the process if the app goes away; it is dropped only
    // after the process has been waited for.
    let (mut child, _job) = start(args)?;
    let stdout = child.stdout.take();
    *lock(running) = Some(child);
    if let Some(out) = stdout {
        for line in BufReader::new(out).lines() {
            match line {
                Ok(l) => each(&l),
                Err(_) => break,
            }
        }
    }
    let child = lock(running).take();
    let ok = match child {
        Some(mut c) => c.wait().map(|s| s.success()).unwrap_or(false),
        None => false,
    };
    Ok(ok)
}

fn status(running: &Mutex<Option<Child>>) -> SpeechMsg {
    let mut ready = Vec::new();
    let mut problem = None;
    let r = run(&command("status", ""), running, |l| match parse_line(l) {
        Some(Line::Unavailable) => problem = Some(UNAVAILABLE.to_string()),
        Some(Line::NeedsRuntime) => problem = Some(NO_RUNTIME.to_string()),
        Some(Line::Model { spec, ready: true }) => ready.push(spec),
        _ => {}
    });
    if let Err(e) = r {
        problem = Some(e);
    }
    log(&format!("speech models: {} ready{}", ready.len(), if problem.is_some() { ", not available" } else { "" }));
    SpeechMsg::Status { ready, problem }
}

/// `wake-model status`: `ready`, `missing` or `unavailable` (an older
/// brain without the command prints nothing useful: unavailable too).
fn wake_status(running: &Mutex<Option<Child>>) -> SpeechMsg {
    let mut state = None;
    let r = run(&command("status", WAKE_MODEL), running, |l| match l.trim() {
        "ready" => state = Some(true),
        "missing" => state = Some(false),
        _ => {}
    });
    match (r, state) {
        (Ok(_), Some(ready)) => SpeechMsg::WakeStatus { ready, problem: None },
        (Err(e), _) => SpeechMsg::WakeStatus { ready: false, problem: Some(e) },
        (Ok(_), None) => SpeechMsg::WakeStatus {
            ready: false,
            problem: Some(WAKE_UNAVAILABLE.into()),
        },
    }
}

fn install(
    spec: &str,
    running: &Mutex<Option<Child>>,
    cancelled: &AtomicBool,
    send: &dyn Fn(SpeechMsg),
) -> SpeechMsg {
    let mut result: Option<Result<(), String>> = None;
    let mut last = -1.0;
    log(&format!("speech model {spec}: install"));
    let r = run(&command("install", spec), running, |l| match parse_line(l) {
        Some(Line::Progress(p)) if p - last >= 0.01 || p >= 1.0 => {
            last = p;
            send(SpeechMsg::Progress {
                spec: spec.into(),
                progress: p,
            });
        }
        Some(Line::Ready) => result = Some(Ok(())),
        Some(Line::Error(why)) => result = Some(Err(why)),
        _ => {}
    });
    if cancelled.swap(false, Ordering::SeqCst) {
        let n = remove_partial(spec);
        log(&format!("speech model {spec}: cancelled ({n} partial files removed)"));
        return SpeechMsg::Cancelled { spec: spec.into() };
    }
    let msg = match (r, result) {
        (Ok(true), Some(Ok(()))) => SpeechMsg::Installed { spec: spec.into() },
        (Err(e), _) | (_, Some(Err(e))) => SpeechMsg::Failed {
            spec: spec.into(),
            why: e,
        },
        _ => SpeechMsg::Failed {
            spec: spec.into(),
            why: "The download stopped. Try again.".into(),
        },
    };
    log(&format!("speech model {spec}: {}", if matches!(msg, SpeechMsg::Installed { .. }) { "ready" } else { "failed" }));
    msg
}

fn remove(spec: &str, running: &Mutex<Option<Child>>) -> SpeechMsg {
    let mut why = None;
    log(&format!("speech model {spec}: remove"));
    let r = run(&command("remove", spec), running, |l| {
        if let Some(Line::Error(e)) = parse_line(l) {
            why = Some(e);
        }
    });
    match (r, why) {
        (Ok(true), None) => SpeechMsg::Removed { spec: spec.into() },
        (Err(e), _) | (_, Some(e)) => SpeechMsg::Failed {
            spec: spec.into(),
            why: e,
        },
        (Ok(false), None) => SpeechMsg::Failed {
            spec: spec.into(),
            why: "Could not remove the model. Close Heffy and try again.".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S7h: the speech process gets the brain's cleaned environment: no
    /// model key and no `FREEFALL_*` setting from outside.
    #[test]
    fn the_speech_process_gets_a_cleaned_environment() {
        let base = vec![
            ("PATH".into(), "C:\\Windows".into()),
            ("HTTPS_PROXY".into(), "http://proxy:8080".into()),
            ("http_proxy".into(), "http://proxy:8080".into()),
            ("All_Proxy".into(), "http://proxy:8080".into()),
            ("NO_PROXY".into(), "*".into()),
            ("OPENAI_API_KEY".into(), "sk-x".into()),
            ("freefall_brain_url".into(), "ws://evil".into()),
            ("FREEFALL_OWNER_TOKEN".into(), "t".into()),
            ("PYTHONUTF8".into(), "0".into()),
        ];
        let env = speech_env(base.clone());
        let names: Vec<String> = env.iter().map(|(k, _)| k.to_string_lossy().to_uppercase()).collect();
        for gone in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "NO_PROXY", "OPENAI_API_KEY", "FREEFALL_BRAIN_URL", "FREEFALL_OWNER_TOKEN"] {
            assert!(!names.iter().any(|n| n == gone), "{gone} in {names:?}");
        }
        assert!(env.iter().any(|(k, v)| k == "PYTHONUTF8" && v == "1"));
        assert!(names.iter().any(|n| n == "PATH"));
        // N7: it is the brain's allow list without keys, nothing of its own.
        assert_eq!(env, crate::brainhost::helper_env(base, &freefall_windows::win::system_dirs()));
    }

    /// S24: the app, the model-install process and the brain agree on the
    /// models folder. Both children get no `FREEFALL_*` variable, so the
    /// app's own cleanup must not follow `FREEFALL_MODELS_DIR` either: it is
    /// always the profile's `.heffy\models`, as for them.
    #[test]
    fn the_models_folder_is_the_one_the_children_use() {
        let env = |k: &str| match k {
            "FREEFALL_MODELS_DIR" => Some(OsString::from("C:\\elsewhere")),
            "USERPROFILE" => Some(OsString::from("C:\\Users\\me")),
            _ => None,
        };
        assert_eq!(models_root_with(env), PathBuf::from("C:\\Users\\me").join(".heffy").join("models"));
        let child = speech_env(vec![("FREEFALL_MODELS_DIR".into(), "C:\\elsewhere".into()), ("USERPROFILE".into(), "C:\\Users\\me".into())]);
        assert!(!child.iter().any(|(k, _)| k == "FREEFALL_MODELS_DIR"));
        assert!(child.iter().any(|(k, v)| k == "USERPROFILE" && v == "C:\\Users\\me"));
        let brain = crate::brainhost::child_env(vec![("FREEFALL_MODELS_DIR".into(), "C:\\elsewhere".into())], &[], "t", &freefall_windows::win::system_dirs());
        assert!(!brain.iter().any(|(k, _)| k == "FREEFALL_MODELS_DIR"));
    }

    /// A brain started by hand never moves an older `.freefall`, and its
    /// models are still found there (`local_speech.models_root`), so the
    /// app cleans that folder too until `.heffy\models` exists.
    #[test]
    fn an_older_builds_models_folder_counts_until_the_new_one_exists() {
        let home = std::env::temp_dir().join(format!("heffy-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".freefall").join("models")).unwrap();
        let env = |k: &str| (k == "USERPROFILE").then(|| home.clone().into_os_string());
        assert_eq!(models_root_with(env), home.join(".freefall").join("models"));
        std::fs::create_dir_all(home.join(".heffy").join("models")).unwrap();
        assert_eq!(models_root_with(env), home.join(".heffy").join("models"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn output_lines_are_read_like_macos() {
        assert_eq!(parse_line("unavailable"), Some(Line::Unavailable));
        assert_eq!(parse_line("needs-runtime"), Some(Line::NeedsRuntime));
        assert_eq!(
            parse_line("parakeet:v3 ready"),
            Some(Line::Model { spec: "parakeet:v3".into(), ready: true })
        );
        assert_eq!(
            parse_line("whisper:small missing\r"),
            Some(Line::Model { spec: "whisper:small".into(), ready: false })
        );
        assert_eq!(parse_line("progress 0.42"), Some(Line::Progress(0.42)));
        assert_eq!(parse_line("progress 7"), Some(Line::Progress(1.0)));
        assert_eq!(parse_line("progress nan"), None);
        assert_eq!(parse_line("ready"), Some(Line::Ready));
        assert_eq!(parse_line("error Download failed (ConnectError)."), Some(Line::Error("Download failed (ConnectError).".into())));
        assert_eq!(parse_line("other:x ready"), None);
        assert_eq!(parse_line("hello"), None);
    }

    #[test]
    fn the_catalog_matches_the_brain() {
        let specs: Vec<_> = CATALOG.iter().map(|m| m.spec).collect();
        assert_eq!(specs, ["parakeet:v3", "canary:180m-flash", "whisper:small", "whisper:turbo"]);
        assert!(info("whisper:small").is_some_and(|m| m.size_mb < 600.0));
    }
}
