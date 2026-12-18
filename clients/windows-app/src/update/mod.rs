//! Built-in updates on Windows: the app's half (design: `src/freefall/update.py`).
//!
//! The brain proves a release: `update check|download --json` asks GitHub,
//! checks the Ed25519-signed `heffy-update.json` against the key shipped in
//! the install, refuses a downgrade, caps the size and checks the SHA-256,
//! over HTTPS to GitHub hosts only, with no proxy from the environment
//! (`http.client`, and [`crate::brainhost::helper_env`] passes no proxy or
//! `FREEFALL_*` variable). The app runs it as a helper (no key, no owner
//! token), the way it runs `speech-model`, and reads one JSON object.
//!
//! What the app adds:
//! - its own reading of that answer ([`parse`]): a version that is not
//!   strictly newer than this app's is refused here too, and a SHA-256, size
//!   and file name the brain reports must look right;
//! - the folder it downloads into, `%LOCALAPPDATA%\Heffy\updates`, which only
//!   this user, Administrators and SYSTEM can change ([`prepare_dir`]);
//! - the install: right before `msiexec` starts, the folder and the installer
//!   are opened so that nobody can change, rename or delete them, the folder
//!   and the file must pass the same owner and DACL rule as the programs
//!   Heffy runs (`trust::hold_trusted`), and the SHA-256 and size of the held
//!   file must match the signed manifest again ([`verify_held`]). The handles
//!   stay open until `msiexec` has finished.
//!
//! The app never restarts by itself. A downloaded update installs when the
//! person quits Heffy, or at once when they press Restart. Both go through a
//! copy of `heffy.exe` in the updates folder ([`launch`], [`finish`]): the
//! installer ends every `heffy.exe` in Program Files, so the copy is the one
//! that waits for `msiexec` and, after Restart, opens the new Heffy.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The manifest's name for this computer.
pub const PLATFORM: &str = "windows-x64";
/// The automatic check asks GitHub at most this often.
pub const CHECK_EVERY: f64 = 24.0 * 3600.0;
/// The first automatic check waits this long after Heffy starts.
pub const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);
/// A check that takes longer is stopped (the brain's own timeout is 10 s per request).
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(90);
/// A download that takes longer is stopped and its part file removed by the brain.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(45 * 60);
/// The same cap as the brain's `MAX_ASSET_BYTES`.
pub const MAX_ASSET_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// The copy of heffy.exe that waits for the installer.
pub const WAITER: &str = "heffy-update.exe";
/// What a finished download leaves for the next start.
pub const READY_FILE: &str = "ready.json";
/// When the last check finished.
pub const LAST_CHECK_FILE: &str = "last-check.json";
/// The waiter's command-line flag (handled in `main` before anything else).
pub const FINISH_FLAG: &str = "--finish-update";
pub const RELEASES_URL: &str = "https://github.com/arcticloud/heffy/releases";

pub const UNREADABLE: &str = "Heffy could not read the update check's answer. Try again later.";
pub const STOP_TASK_FIRST: &str = "Stop the current task first. Heffy closes to install the update.";
pub const NO_BRAIN: &str = "Heffy could not run its update check, because the brain is missing. Reinstall Heffy.";

// ------------------------------------------------------------------ versions

/// MAJOR.MINOR.PATCH, each 0 or without leading zeros and at most six digits
/// (the brain's SEMVER), nothing else.
pub fn version(text: &str) -> Option<(u32, u32, u32)> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut n = [0u32; 3];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()) || (p.len() > 1 && p.starts_with('0'))
        {
            return None;
        }
        n[i] = p.parse().ok()?;
    }
    Some((n[0], n[1], n[2]))
}

/// Strictly newer and both well formed: never a downgrade or the same version again.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((version(candidate), version(current)), (Some(c), Some(v)) if c > v)
}

/// A file name the brain may write: the manifest's ASSET_NAME, and an `.msi`.
pub fn safe_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && !name.contains("..")
        && name.to_ascii_lowercase().ends_with(".msi")
}

fn sha_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// ------------------------------------------------------------- the answer

/// A verified newer release (`check`), or a verified file on disk (`download`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub version: String,
    /// The installer's file name in the release (and in the updates folder).
    pub name: String,
    pub sha256: String,
    pub size: u64,
    pub notes_url: String,
    pub releases_url: String,
    /// Where `download` put it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Available(Offer),
    Downloaded(Offer),
    UpToDate(String),
    /// This build ships no update key: nothing can be verified, nothing was asked.
    NoKey(String),
    NoBuild(String),
    Failed(String),
}

#[derive(Deserialize)]
struct Raw {
    status: String,
    version: Option<String>,
    tag: Option<String>,
    platform: Option<String>,
    notes_url: Option<String>,
    releases_url: Option<String>,
    asset: Option<RawAsset>,
    path: Option<String>,
    message: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    size: u64,
    sha256: String,
}

/// Only GitHub pages are opened from an answer.
fn github_url(u: Option<String>) -> String {
    u.filter(|u| u.starts_with("https://github.com/arcticloud/heffy/") && !u.contains(char::is_whitespace))
        .unwrap_or_else(|| RELEASES_URL.to_string())
}

/// The last `{...}` line `update check|download --json` printed. Any
/// surprise is a plain failure; an offer that is not strictly newer than
/// `current`, or not for this computer, is refused here too.
pub fn parse(stdout: &str, current: &str) -> Outcome {
    let Some(line) = stdout.lines().rev().map(str::trim).find(|l| l.starts_with('{')) else {
        return Outcome::Failed(UNREADABLE.into());
    };
    let Ok(raw) = serde_json::from_str::<Raw>(line) else {
        return Outcome::Failed(UNREADABLE.into());
    };
    let say = |m: Option<String>, or: &str| m.filter(|m| !m.trim().is_empty()).unwrap_or_else(|| or.to_string());
    match raw.status.as_str() {
        "up_to_date" => Outcome::UpToDate(say(raw.message, "Heffy is up to date.")),
        "no_key" => Outcome::NoKey(say(raw.message, "This build cannot verify updates.")),
        "no_build" => Outcome::NoBuild(say(
            raw.message,
            "There is no Heffy build for this computer in the new release.",
        )),
        "error" => Outcome::Failed(say(raw.error, UNREADABLE)),
        st @ ("available" | "downloaded") => {
            let (Some(v), Some(tag), Some(a)) = (raw.version, raw.tag, raw.asset) else {
                return Outcome::Failed(UNREADABLE.into());
            };
            if tag != format!("v{v}")
                || raw.platform.as_deref() != Some(PLATFORM)
                || !safe_name(&a.name)
                || !sha_hex(&a.sha256)
                || a.size == 0
                || a.size > MAX_ASSET_BYTES
            {
                return Outcome::Failed(UNREADABLE.into());
            }
            if !is_newer(&v, current) {
                return Outcome::Failed(format!(
                    "The update would not be newer than {current}, so it was refused."
                ));
            }
            let mut offer = Offer {
                version: v,
                name: a.name,
                sha256: a.sha256,
                size: a.size,
                notes_url: github_url(raw.notes_url),
                releases_url: github_url(raw.releases_url),
                path: None,
            };
            if st == "available" {
                return Outcome::Available(offer);
            }
            match raw.path.map(PathBuf::from) {
                Some(p) if p.is_absolute() && p.file_name().is_some_and(|f| f == offer.name.as_str()) => {
                    offer.path = Some(p);
                    Outcome::Downloaded(offer)
                }
                _ => Outcome::Failed(UNREADABLE.into()),
            }
        }
        _ => Outcome::Failed(UNREADABLE.into()),
    }
}

/// A download progress line on stderr: `{"progress": N, "total": M}`.
pub fn progress(line: &str) -> Option<f64> {
    #[derive(Deserialize)]
    struct P {
        progress: u64,
        total: u64,
    }
    let p: P = serde_json::from_str(line.trim()).ok()?;
    (p.total > 0).then(|| (p.progress as f64 / p.total as f64).clamp(0.0, 1.0))
}

pub fn check_args(current: &str) -> Vec<String> {
    [
        "update",
        "check",
        "--json",
        "--current",
        current,
        "--platform",
        PLATFORM,
    ]
    .map(String::from)
    .to_vec()
}

pub fn download_args(current: &str, dir: &Path) -> Vec<String> {
    let mut v = [
        "update",
        "download",
        "--json",
        "--progress",
        "--current",
        current,
        "--platform",
        PLATFORM,
    ]
    .map(String::from)
    .to_vec();
    v.push("--to".into());
    v.push(dir.to_string_lossy().into_owned());
    v
}

/// The automatic check is due: on (the notice was seen, or turned on in
/// Settings), and a day since the last one (or a clock that went back).
pub fn due(auto: Option<bool>, last_check: f64, now: f64) -> bool {
    auto == Some(true) && (last_check <= 0.0 || now - last_check >= CHECK_EVERY || now < last_check)
}

// ------------------------------------------------------- the updates folder

/// `%LOCALAPPDATA%\Heffy\updates` for the app's local folder.
pub fn updates_dir(local_dir: &Path) -> PathBuf {
    local_dir.join("updates")
}

/// A verified download waiting to be installed, kept across starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Staged {
    pub version: String,
    pub name: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub notes_url: String,
}

impl Staged {
    pub fn of(o: &Offer) -> Staged {
        Staged {
            version: o.version.clone(),
            name: o.name.clone(),
            sha256: o.sha256.clone(),
            size: o.size,
            notes_url: o.notes_url.clone(),
        }
    }

    /// Well formed (it is read back from a file).
    pub fn valid(&self) -> bool {
        version(&self.version).is_some()
            && safe_name(&self.name)
            && sha_hex(&self.sha256)
            && self.size > 0
            && self.size <= MAX_ASSET_BYTES
    }
}

pub fn save_staged(dir: &Path, s: &Staged) -> Result<(), String> {
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(READY_FILE), text).map_err(|e| format!("Could not keep the update: {e}"))
}

/// What a start finds in the folder: a staged update newer than `current`
/// whose file is there at its size; anything else is cleaned away (an
/// update that was installed, a failed download, an older waiter).
pub fn startup(dir: &Path, current: &str) -> Option<Staged> {
    let staged = std::fs::read_to_string(dir.join(READY_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Staged>(&t).ok())
        .filter(|s| s.valid() && is_newer(&s.version, current))
        .filter(|s| std::fs::metadata(dir.join(&s.name)).is_ok_and(|m| m.is_file() && m.len() == s.size));
    clean(dir, staged.as_ref());
    staged
}

/// Removes everything in the folder except the staged installer, its file
/// and the last-check time. A file in use (the waiter still running) stays.
pub fn clean(dir: &Path, keep: Option<&Staged>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let keep_it = name == LAST_CHECK_FILE
            || name == "update.log"
            || keep.is_some_and(|s| name == s.name || name == READY_FILE);
        if keep_it || e.file_type().map(|t| t.is_dir()).unwrap_or(true) {
            continue;
        }
        let _ = std::fs::remove_file(e.path());
    }
}

pub fn read_last_check(dir: &Path) -> f64 {
    std::fs::read_to_string(dir.join(LAST_CHECK_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("at").and_then(|a| a.as_f64()))
        .filter(|a| a.is_finite() && *a >= 0.0)
        .unwrap_or(0.0)
}

pub fn write_last_check(dir: &Path, at: f64) {
    let _ = std::fs::write(dir.join(LAST_CHECK_FILE), serde_json::json!({ "at": at }).to_string());
}

/// Creates the folder. On Windows its permissions are replaced with exactly
/// this user, Administrators and SYSTEM (full control, inherited by what is
/// inside, nothing inherited from above), and then it must pass the owner
/// and DACL rule; anything else refuses updates.
pub fn prepare_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not make the updates folder: {e}"))?;
    #[cfg(windows)]
    {
        win::protect(dir)?;
        if !freefall_windows::trust::only_trusted_can_write(dir) {
            return Err(
                "The updates folder can be changed by other accounts, so Heffy does not update from it.".into(),
            );
        }
    }
    Ok(())
}

// ------------------------------------------------------------- the worker

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateReq {
    Check { current: String },
    Download { current: String, dir: PathBuf },
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateMsg {
    Checked(Outcome),
    Progress(f64),
    Downloaded(Outcome),
}

pub trait UpdatePort {
    fn send(&mut self, req: UpdateReq);
    /// This copy is the installed one (Program Files\Heffy\bin\heffy.exe), so
    /// an update can replace it.
    fn can_install(&self) -> bool;
    /// Starts the waiter for `s` (see [`launch`]); the app quits after.
    fn launch(&mut self, dir: &Path, s: &Staged, relaunch: bool) -> Result<(), String>;
}

/// One brain `update` command at a time, on its own thread.
pub struct UpdateWorker {
    tx: Sender<UpdateReq>,
    can_install: bool,
}

impl UpdateWorker {
    pub fn spawn(
        out: Sender<crate::controller::ports::Internal>,
        wake: crate::controller::ports::Wake,
    ) -> Result<UpdateWorker, String> {
        use crate::controller::ports::Internal;
        let (tx, rx) = channel::<UpdateReq>();
        std::thread::Builder::new()
            .name("heffy-updates".into())
            .spawn(move || {
                let send = |m: UpdateMsg| {
                    if out.send(Internal::Update(m)).is_ok() {
                        wake();
                    }
                };
                while let Ok(req) = rx.recv() {
                    match req {
                        UpdateReq::Check { current } => {
                            let o = match run(&check_args(&current), CHECK_TIMEOUT, &mut |_| {}) {
                                Ok(out) => parse(&out, &current),
                                Err(e) => Outcome::Failed(e),
                            };
                            send(UpdateMsg::Checked(o));
                        }
                        UpdateReq::Download { current, dir } => {
                            let mut last = -1.0;
                            let o = match run(&download_args(&current, &dir), DOWNLOAD_TIMEOUT, &mut |l| {
                                if let Some(p) = progress(l)
                                    && p - last >= 0.01
                                {
                                    last = p;
                                    send(UpdateMsg::Progress(p));
                                }
                            }) {
                                Ok(out) => parse(&out, &current),
                                Err(e) => Outcome::Failed(e),
                            };
                            send(UpdateMsg::Downloaded(o));
                        }
                    }
                }
            })
            .map_err(|e| format!("cannot start the update thread: {e}"))?;
        Ok(UpdateWorker {
            tx,
            can_install: installed_here(),
        })
    }
}

impl UpdatePort for UpdateWorker {
    fn send(&mut self, req: UpdateReq) {
        let _ = self.tx.send(req);
    }
    fn can_install(&self) -> bool {
        self.can_install
    }
    fn launch(&mut self, dir: &Path, s: &Staged, relaunch: bool) -> Result<(), String> {
        launch(dir, s, relaunch)
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The brain's `update ...` with no console window, in a kill-on-close job,
/// the helper environment (no key, no owner token, no proxy, no
/// `FREEFALL_*`). Returns its stdout; each stderr line goes to `each`.
fn run(args: &[String], timeout: Duration, each: &mut dyn FnMut(&str)) -> Result<String, String> {
    let exe = std::env::current_exe().unwrap_or_default();
    let launcher = crate::brainhost::Launcher::find(&exe).ok_or(NO_BRAIN)?;
    let env = crate::brainhost::helper_env(std::env::vars_os(), &freefall_windows::win::system_dirs());
    let mut cmd = Command::new(&launcher.program);
    cmd.args(&launcher.prefix)
        .args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = launcher.program.parent().filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    let _held = launcher.pin()?;
    let (mut child, _job): (Child, _) = freefall_windows::brain::spawn_contained(&mut cmd, CREATE_NO_WINDOW)
        .map_err(|e| format!("Could not run the update check ({e})."))?;
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = o.take(1 << 20).read_to_string(&mut s);
        }
        s
    });
    let (ltx, lrx) = channel::<String>();
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            for l in BufReader::new(err).lines().map_while(Result::ok) {
                if ltx.send(l).is_err() {
                    break;
                }
            }
        });
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        for l in lrx.try_iter() {
            each(&l);
        }
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break None,
        }
    };
    for l in lrx.try_iter() {
        each(&l);
    }
    let out = reader.join().unwrap_or_default();
    match status {
        Some(_) => Ok(out),
        None => Err("The update check did not finish in time. Try again later.".into()),
    }
}

// ---------------------------------------------------------------- install

/// `<Program Files>\Heffy\bin\heffy.exe`, where the MSI always installs.
pub fn installed_exe() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        win::program_files().map(|p| p.join("Heffy").join("bin").join("heffy.exe"))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// This process is the installed heffy.exe (not a developer build, not the waiter).
pub fn installed_here() -> bool {
    let (Some(want), Ok(me)) = (installed_exe(), std::env::current_exe()) else {
        return false;
    };
    same_path(&want, &me)
}

fn same_path(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| {
        p.to_string_lossy()
            .trim_start_matches(r"\\?\")
            .replace('/', "\\")
            .to_lowercase()
    };
    n(a) == n(b)
}

/// `msiexec /i <file> /passive /norestart`: the installer's progress bar,
/// Windows' own permission prompt, no question of ours and never a restart
/// of the computer. `System32\msiexec.exe` by full path.
pub fn msiexec_command(system32: &str, msi: &Path) -> (PathBuf, Vec<OsString>) {
    (
        Path::new(system32).join("msiexec.exe"),
        vec![
            "/i".into(),
            msi.as_os_str().to_owned(),
            "/passive".into(),
            "/norestart".into(),
        ],
    )
}

/// The waiter's arguments.
pub fn waiter_args(s: &Staged, relaunch: bool, app_pid: u32) -> Vec<String> {
    let mut v = vec![
        FINISH_FLAG.to_string(),
        "--wait-pid".into(),
        app_pid.to_string(),
        "--file".into(),
        s.name.clone(),
        "--version".into(),
        s.version.clone(),
        "--sha256".into(),
        s.sha256.clone(),
        "--size".into(),
        s.size.to_string(),
    ];
    if relaunch {
        v.push("--relaunch".into());
    }
    v
}

/// Reads the waiter's arguments back; anything unexpected is refused.
pub fn parse_waiter_args(args: &[String]) -> Result<(Staged, bool, Option<u32>), String> {
    let mut s = Staged {
        version: String::new(),
        name: String::new(),
        sha256: String::new(),
        size: 0,
        notes_url: String::new(),
    };
    let mut relaunch = false;
    let mut wait = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--file" => s.name = val()?,
            "--version" => s.version = val()?,
            "--sha256" => s.sha256 = val()?,
            "--size" => s.size = val()?.parse().map_err(|_| "--size is not a number".to_string())?,
            "--relaunch" => relaunch = true,
            "--wait-pid" => wait = Some(val()?.parse().map_err(|_| "--wait-pid is not a number".to_string())?),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if !s.valid() {
        return Err("the update to install is not described correctly".into());
    }
    Ok((s, relaunch, wait))
}

/// SHA-256 of everything `r` reads, and how many bytes; stops past `cap`.
pub fn hash_reader(r: &mut dyn Read, cap: u64) -> Result<(String, u64), String> {
    let mut h = sha::Sha256::new()?;
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let got = r
            .read(&mut buf)
            .map_err(|e| format!("Could not read the update: {e}"))?;
        if got == 0 {
            break;
        }
        n += got as u64;
        if n > cap {
            return Err("The update is larger than the signed manifest says, so it was not installed.".into());
        }
        h.update(&buf[..got])?;
    }
    Ok((h.finish()?, n))
}

/// The folder and the installer, opened so nobody can change, rename or
/// delete them while held, both passing the owner and DACL rule, and the
/// held file's size and SHA-256 matching the signed manifest. Keep the
/// returned handles until `msiexec` has finished.
pub fn verify_held(dir: &Path, s: &Staged) -> Result<Vec<std::fs::File>, String> {
    if !s.valid() {
        return Err("The update to install is not described correctly.".into());
    }
    let refuse =
        "The updates folder or the downloaded installer can be changed by other accounts, so it was not installed.";
    let folder = freefall_windows::trust::hold_trusted(dir).ok_or(refuse)?;
    let msi = dir.join(&s.name);
    let mut file = freefall_windows::trust::hold_trusted(&msi).ok_or(refuse)?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(refuse.into());
    }
    let (hash, size) = hash_reader(&mut file, s.size)?;
    if size != s.size || hash != s.sha256 {
        return Err("The downloaded installer no longer matches the signed manifest, so it was not installed.".into());
    }
    Ok(vec![folder, file])
}

/// Hands the staged update to the waiter and returns: a copy of this exe in
/// the updates folder (checked byte for byte against this one while held),
/// started with the update's description. The app quits right after.
pub fn launch(dir: &Path, s: &Staged, relaunch: bool) -> Result<(), String> {
    prepare_dir(dir)?;
    // The installer is checked here first, so a bad file never starts anything.
    drop(verify_held(dir, s)?);
    let me = std::env::current_exe().map_err(|e| format!("Could not find Heffy's own program: {e}"))?;
    let waiter = dir.join(WAITER);
    let _ = std::fs::remove_file(&waiter);
    std::fs::copy(&me, &waiter).map_err(|e| format!("Could not prepare the update: {e}"))?;
    let refuse = "The update helper could not be prepared safely, so nothing was installed.";
    let mut held = freefall_windows::trust::hold_trusted(&waiter).ok_or(refuse)?;
    let (want, _) = hash_reader(&mut std::fs::File::open(&me).map_err(|e| e.to_string())?, u64::MAX)?;
    let (got, _) = hash_reader(&mut held, u64::MAX)?;
    if want != got {
        return Err(refuse.into());
    }
    let mut cmd = Command::new(&waiter);
    cmd.args(waiter_args(s, relaunch, std::process::id()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Not in the app's kill-on-close job (it outlives the app), no console.
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
    }
    let started = cmd.spawn().or_else(|_| {
        // Started inside a job that allows no breakaway: the waiter then ends
        // with that job, which is still after this app has quit.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.spawn()
    });
    started.map_err(|e| format!("Could not start the update: {e}"))?;
    drop(held);
    Ok(())
}

/// The waiter (`heffy-update.exe --finish-update ...`): checks the held
/// installer again right before it starts `msiexec`, keeps it held while
/// `msiexec` runs, then (after Restart) opens the installed Heffy, which is
/// the new one unless the person declined Windows' prompt.
pub fn finish(args: &[String]) -> Result<(), String> {
    let (s, relaunch, app) = parse_waiter_args(args)?;
    // The app quits right after starting this; the installer would end it
    // anyway, but it gets to save its history first.
    if let Some(pid) = app {
        wait_for_exit(pid, Duration::from_secs(30));
    }
    let dir = updates_dir(&crate::settings::local_dir());
    let log = |m: &str| {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("update.log"))
            .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{m}\n").as_bytes()));
    };
    let held = match verify_held(&dir, &s) {
        Ok(h) => h,
        Err(e) => {
            log(&format!("not installed: {e}"));
            return reopen(relaunch, &log);
        }
    };
    let sys = freefall_windows::win::system_dirs();
    if sys.system32.is_empty() {
        log("not installed: the system folder is unknown");
        return reopen(relaunch, &log);
    }
    let (program, margs) = msiexec_command(&sys.system32, &dir.join(&s.name));
    log(&format!("installing Heffy {}", s.version));
    let code = Command::new(program)
        .args(margs)
        .current_dir(&sys.system32)
        .status()
        .map(|st| st.code().unwrap_or(-1))
        .unwrap_or(-1);
    drop(held);
    // 0 done, 3010 done (a restart of Windows is due), 1602 the person said no.
    log(&format!("msiexec ended with {code}"));
    reopen(relaunch, &log)
}

/// Waits up to `max` for process `pid` to end (no wait if it is gone).
fn wait_for_exit(pid: u32, max: Duration) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
        // SAFETY: a handle with SYNCHRONIZE only, closed after the wait.
        unsafe {
            if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                let _ = WaitForSingleObject(h, max.as_millis().min(u32::MAX as u128) as u32);
                let _ = CloseHandle(h);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, max);
    }
}

/// After Restart: the installed heffy.exe, if only trusted accounts can change it.
fn reopen(relaunch: bool, log: &dyn Fn(&str)) -> Result<(), String> {
    if !relaunch {
        return Ok(());
    }
    let Some(exe) = installed_exe() else { return Ok(()) };
    if !freefall_windows::trust::only_trusted_can_write(&exe) {
        log("Heffy was not opened again: its program is not where only administrators can change it");
        return Ok(());
    }
    let mut cmd = Command::new(&exe);
    if let Some(d) = exe.parent() {
        cmd.current_dir(d);
    }
    match cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => log("opened Heffy again"),
        Err(e) => log(&format!("could not open Heffy again: {e}")),
    }
    Ok(())
}

// ------------------------------------------------------------------ SHA-256

#[cfg(windows)]
mod sha {
    use windows::Win32::Security::Cryptography::{
        BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
        BCryptHashData,
    };

    /// Streaming SHA-256 with Windows' CNG.
    pub struct Sha256(BCRYPT_HASH_HANDLE);

    impl Sha256 {
        pub fn new() -> Result<Sha256, String> {
            let mut h = BCRYPT_HASH_HANDLE::default();
            // SAFETY: the pseudo handle of the SHA-256 provider; no object buffer (CNG allocates).
            let st = unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, None, None, 0) };
            if st.is_err() {
                return Err("SHA-256 is not available".into());
            }
            Ok(Sha256(h))
        }
        pub fn update(&mut self, data: &[u8]) -> Result<(), String> {
            // SAFETY: a live hash handle and a borrowed slice.
            let st = unsafe { BCryptHashData(self.0, data, 0) };
            if st.is_err() {
                Err("SHA-256 failed".into())
            } else {
                Ok(())
            }
        }
        pub fn finish(self) -> Result<String, String> {
            let mut out = [0u8; 32];
            // SAFETY: a live hash handle and a 32-byte output.
            let st = unsafe { BCryptFinishHash(self.0, &mut out, 0) };
            if st.is_err() {
                return Err("SHA-256 failed".into());
            }
            Ok(out.iter().map(|b| format!("{b:02x}")).collect())
        }
    }

    impl Drop for Sha256 {
        fn drop(&mut self) {
            // SAFETY: the handle made in new, destroyed once.
            unsafe {
                let _ = BCryptDestroyHash(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
mod sha {
    pub struct Sha256;
    impl Sha256 {
        pub fn new() -> Result<Sha256, String> {
            Err("SHA-256 is checked on Windows only".into())
        }
        pub fn update(&mut self, _: &[u8]) -> Result<(), String> {
            Ok(())
        }
        pub fn finish(self) -> Result<String, String> {
            Err("SHA-256 is checked on Windows only".into())
        }
    }
}

// ------------------------------------------------------------ Windows bits

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    const SE_FILE_OBJECT: i32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x4;
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
    const SDDL_REVISION_1: u32 = 1;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text: *const u16,
            revision: u32,
            sd: *mut *mut c_void,
            len: *mut u32,
        ) -> i32;
        fn GetSecurityDescriptorDacl(
            sd: *mut c_void,
            present: *mut i32,
            dacl: *mut *mut c_void,
            defaulted: *mut i32,
        ) -> i32;
        fn SetNamedSecurityInfoW(
            name: *const u16,
            object_type: i32,
            info: u32,
            owner: *mut c_void,
            group: *mut c_void,
            dacl: *mut c_void,
            sacl: *mut c_void,
        ) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(mem: *mut c_void) -> *mut c_void;
    }

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    /// This user, Administrators and SYSTEM, full control, inherited by
    /// files and folders inside; nothing inherited from above.
    pub fn protect(dir: &Path) -> Result<(), String> {
        let user = freefall_windows::trust::current_user_sid().ok_or("Could not read this account's id.")?;
        let sddl = format!("D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)");
        let mut sd: *mut c_void = std::ptr::null_mut();
        // SAFETY: a NUL-terminated string; the descriptor is freed with LocalFree below.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(sddl.as_ref()).as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err("Could not describe the updates folder's permissions.".into());
            }
            let (mut present, mut dacl, mut defaulted) = (0i32, std::ptr::null_mut(), 0i32);
            let ok = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) != 0 && present != 0;
            let err = if ok {
                SetNamedSecurityInfoW(
                    wide(dir.as_os_str()).as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    dacl,
                    std::ptr::null_mut(),
                )
            } else {
                1
            };
            LocalFree(sd);
            if err != 0 {
                return Err(format!("Could not set the updates folder's permissions (error {err})."));
            }
        }
        Ok(())
    }

    /// FOLDERID_ProgramFiles (the 64-bit Program Files for a 64-bit app).
    pub fn program_files() -> Option<PathBuf> {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
        // SAFETY: the returned string is freed with CoTaskMemFree.
        unsafe {
            let p = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const c_void));
            s.map(PathBuf::from)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn answer(status: &str, version: &str, extra: &str) -> String {
        format!(
            r#"{{"status":"{status}","current":"0.2.0","version":"{version}","tag":"v{version}","platform":"windows-x64","notes_url":"https://github.com/arcticloud/heffy/releases/tag/v{version}","releases_url":"https://github.com/arcticloud/heffy/releases","asset":{{"name":"Heffy-windows-x64.msi","size":1234,"sha256":"{SHA}","publisher":null,"team_id":null}}{extra}}}"#
        )
    }

    #[test]
    fn versions_are_strict_and_only_newer_counts() {
        assert_eq!(version("1.2.3"), Some((1, 2, 3)));
        for bad in [
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.2.x",
            "v1.2.3",
            "1.2.3-rc1",
            "",
            " 1.2.3",
            "1234567.0.0",
        ] {
            assert_eq!(version(bad), None, "{bad}");
        }
        assert!(is_newer("0.3.0", "0.2.9") && is_newer("0.2.10", "0.2.9") && is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.2.0", "0.2.0"), "the same version is no update");
        assert!(!is_newer("0.1.9", "0.2.0"), "never a downgrade");
        assert!(!is_newer("0.3.0", "junk") && !is_newer("junk", "0.2.0"));
    }

    #[test]
    fn an_offer_is_read_and_checked_again() {
        let o = parse(&format!("note: x\n{}\n", answer("available", "0.3.0", "")), "0.2.0");
        let Outcome::Available(o) = o else { panic!("{o:?}") };
        assert_eq!(
            (o.version.as_str(), o.name.as_str(), o.size),
            ("0.3.0", "Heffy-windows-x64.msi", 1234)
        );
        // No downgrade, even if the brain said available (the app's own check).
        assert!(
            matches!(parse(&answer("available", "0.2.0", ""), "0.2.0"), Outcome::Failed(m) if m.contains("not be newer"))
        );
        assert!(matches!(
            parse(&answer("available", "0.1.0", ""), "0.2.0"),
            Outcome::Failed(_)
        ));
        // A tag that is not the version, another platform, a bad hash or name: refused.
        let bad = [
            answer("available", "0.3.0", "").replace("\"tag\":\"v0.3.0\"", "\"tag\":\"v0.4.0\""),
            answer("available", "0.3.0", "").replace("windows-x64\",\"notes", "macos-arm64\",\"notes"),
            answer("available", "0.3.0", "").replace(SHA, "XYZ"),
            answer("available", "0.3.0", "").replace("Heffy-windows-x64.msi", "..\\\\evil.msi"),
            answer("available", "0.3.0", "").replace("Heffy-windows-x64.msi", "Heffy.exe"),
            answer("available", "0.3.0", "").replace("\"size\":1234", "\"size\":0"),
            answer("available", "0.3.0", "").replace("\"size\":1234", "\"size\":4294967296"),
            "not json".into(),
            "".into(),
            r#"{"status":"surprise"}"#.into(),
        ];
        for b in bad {
            assert!(matches!(parse(&b, "0.2.0"), Outcome::Failed(_)), "{b}");
        }
        // Links in the answer open only Heffy's GitHub pages.
        let o = parse(
            &answer("available", "0.3.0", "").replace(
                "https://github.com/arcticloud/heffy/releases/tag/v0.3.0",
                "https://evil.example/x",
            ),
            "0.2.0",
        );
        let Outcome::Available(o) = o else { panic!() };
        assert_eq!(o.notes_url, RELEASES_URL);
    }

    #[test]
    fn a_download_must_name_its_file() {
        let ok = answer(
            "downloaded",
            "0.3.0",
            r#","path":"C:\\Users\\a\\AppData\\Local\\Heffy\\updates\\Heffy-windows-x64.msi""#,
        );
        assert!(matches!(parse(&ok, "0.2.0"), Outcome::Downloaded(o) if o.path.is_some()));
        let other = answer("downloaded", "0.3.0", r#","path":"C:\\Users\\a\\Downloads\\other.msi""#);
        assert!(matches!(parse(&other, "0.2.0"), Outcome::Failed(_)));
        let relative = answer("downloaded", "0.3.0", r#","path":"Heffy-windows-x64.msi""#);
        assert!(matches!(parse(&relative, "0.2.0"), Outcome::Failed(_)));
    }

    #[test]
    fn the_other_answers() {
        assert_eq!(
            parse(r#"{"status":"up_to_date","message":"Heffy is up to date."}"#, "0.2.0"),
            Outcome::UpToDate("Heffy is up to date.".into())
        );
        assert!(matches!(
            parse(r#"{"status":"no_key","message":"no key"}"#, "0.2.0"),
            Outcome::NoKey(_)
        ));
        assert!(matches!(
            parse(r#"{"status":"no_build","message":"none"}"#, "0.2.0"),
            Outcome::NoBuild(_)
        ));
        assert_eq!(
            parse(
                r#"{"status":"error","error":"GitHub is limiting requests right now."}"#,
                "0.2.0"
            ),
            Outcome::Failed("GitHub is limiting requests right now.".into())
        );
        assert_eq!(progress(r#"{"progress": 50, "total": 200}"#), Some(0.25));
        assert_eq!(progress(r#"{"progress": 5, "total": 0}"#), None);
        assert_eq!(progress("note: x"), None);
    }

    #[test]
    fn the_commands_name_this_platform_and_folder() {
        assert_eq!(
            check_args("0.2.0"),
            [
                "update",
                "check",
                "--json",
                "--current",
                "0.2.0",
                "--platform",
                "windows-x64"
            ]
        );
        let d = download_args("0.2.0", Path::new(r"C:\u\updates"));
        assert_eq!(&d[..2], ["update", "download"]);
        assert!(d.windows(2).any(|w| w[0] == "--to" && w[1] == r"C:\u\updates"));
        assert!(d.contains(&"--progress".to_string()));
    }

    #[test]
    fn the_daily_check_is_opt_in_and_daily() {
        let now = 1_000_000.0;
        assert!(!due(None, 0.0, now), "nothing before the notice was seen");
        assert!(!due(Some(false), 0.0, now), "off is off");
        assert!(due(Some(true), 0.0, now));
        assert!(!due(Some(true), now - 3600.0, now));
        assert!(due(Some(true), now - CHECK_EVERY, now));
        assert!(due(Some(true), now + 3600.0, now), "a clock that went back");
    }

    #[test]
    fn the_waiter_reads_back_exactly_what_it_was_given() {
        let s = Staged {
            version: "0.3.0".into(),
            name: "Heffy-windows-x64.msi".into(),
            sha256: SHA.into(),
            size: 9,
            notes_url: String::new(),
        };
        let a = waiter_args(&s, true, 77);
        assert_eq!(a[0], FINISH_FLAG);
        assert_eq!(parse_waiter_args(&a[1..]), Ok((s.clone(), true, Some(77))));
        assert_eq!(
            parse_waiter_args(&waiter_args(&s, false, 5)[1..]),
            Ok((s.clone(), false, Some(5)))
        );
        for bad in [
            vec![
                "--file",
                r"..\x.msi",
                "--version",
                "0.3.0",
                "--sha256",
                SHA,
                "--size",
                "9",
            ],
            vec![
                "--file",
                r"C:\x.msi",
                "--version",
                "0.3.0",
                "--sha256",
                SHA,
                "--size",
                "9",
            ],
            vec!["--file", "x.msi", "--version", "0.3", "--sha256", SHA, "--size", "9"],
            vec![
                "--file",
                "x.msi",
                "--version",
                "0.3.0",
                "--sha256",
                "abc",
                "--size",
                "9",
            ],
            vec!["--file", "x.msi", "--version", "0.3.0", "--sha256", SHA, "--size", "0"],
            vec![
                "--file",
                "x.msi",
                "--version",
                "0.3.0",
                "--sha256",
                SHA,
                "--size",
                "9",
                "--msi",
                "y",
            ],
            vec!["--file"],
        ] {
            let v: Vec<String> = bad.iter().map(|s| s.to_string()).collect();
            assert!(parse_waiter_args(&v).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn msiexec_runs_from_system32_quietly_and_never_restarts_windows() {
        let (p, a) = msiexec_command(
            r"C:\Windows\system32",
            Path::new(r"C:\Users\a b\AppData\Local\Heffy\updates\Heffy-windows-x64.msi"),
        );
        assert_eq!(p, Path::new(r"C:\Windows\system32\msiexec.exe"));
        let a: Vec<String> = a.iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(
            a,
            [
                "/i",
                r"C:\Users\a b\AppData\Local\Heffy\updates\Heffy-windows-x64.msi",
                "/passive",
                "/norestart"
            ]
        );
    }

    #[test]
    fn a_staged_update_survives_a_start_only_while_it_is_newer_and_whole() {
        let dir = std::env::temp_dir().join(format!("heffy-upd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = Staged {
            version: "0.3.0".into(),
            name: "Heffy-windows-x64.msi".into(),
            sha256: SHA.into(),
            size: 4,
            notes_url: String::new(),
        };
        std::fs::write(dir.join(&s.name), b"abcd").unwrap();
        std::fs::write(dir.join(".download-x.part"), b"zz").unwrap();
        std::fs::write(dir.join(WAITER), b"old").unwrap();
        save_staged(&dir, &s).unwrap();
        write_last_check(&dir, 42.0);
        assert_eq!(startup(&dir, "0.2.0"), Some(s.clone()));
        assert!(dir.join(&s.name).exists() && !dir.join(".download-x.part").exists() && !dir.join(WAITER).exists());
        assert_eq!(read_last_check(&dir), 42.0);
        // Installed now (the app is 0.3.0): everything goes but the last check.
        assert_eq!(startup(&dir, "0.3.0"), None);
        assert!(!dir.join(&s.name).exists() && !dir.join(READY_FILE).exists());
        assert_eq!(read_last_check(&dir), 42.0);
        // A file of the wrong size is not offered.
        std::fs::write(dir.join(&s.name), b"abc").unwrap();
        save_staged(&dir, &s).unwrap();
        assert_eq!(startup(&dir, "0.2.0"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The brain's own answers on the Windows path, as tests/test_update_windows.py
    /// recorded them (fake GitHub on 127.0.0.1, every trust rule exercised there).
    #[test]
    fn the_brains_real_answers_parse() {
        let available = include_str!("../../../tests/fixtures/update-windows/available.json");
        let downloaded = include_str!("../../../tests/fixtures/update-windows/downloaded.json");
        let refused = include_str!("../../../tests/fixtures/update-windows/error-signature.json");
        let current = include_str!("../../../tests/fixtures/update-windows/up_to_date.json");
        let no_key = include_str!("../../../tests/fixtures/update-windows/no_key.json");
        let Outcome::Available(o) = parse(available, "0.2.0") else {
            panic!("{available}")
        };
        assert_eq!(
            (o.version.as_str(), o.name.as_str(), o.size),
            ("0.3.0", "Heffy-windows-x64.msi", 60000)
        );
        assert_eq!(o.notes_url, "https://github.com/arcticloud/heffy/releases/tag/v0.3.0");
        let Outcome::Downloaded(o) = parse(downloaded, "0.2.0") else {
            panic!("{downloaded}")
        };
        assert_eq!(
            o.path.as_deref(),
            Some(Path::new(
                r"C:\Users\you\AppData\Local\Heffy\updates\Heffy-windows-x64.msi"
            ))
        );
        assert_eq!(
            parse(refused, "0.2.0"),
            Outcome::Failed("The update is not signed by Heffy's update key, so it was refused.".into())
        );
        assert_eq!(
            parse(current, "0.3.0"),
            Outcome::UpToDate("Heffy is up to date.".into())
        );
        assert!(matches!(parse(no_key, "0.2.0"), Outcome::NoKey(m) if m.contains("releases page")));
        // The same release, once this app is that version: refused, never reinstalled.
        assert!(matches!(parse(available, "0.3.0"), Outcome::Failed(_)));
        assert!(matches!(parse(downloaded, "0.4.0"), Outcome::Failed(_)));
    }

    /// No proxy, key, owner token or test feed from the app's environment
    /// reaches the brain's update command (it gets the helper environment).
    #[test]
    fn the_update_command_gets_no_proxy_key_or_test_feed() {
        let base: Vec<(OsString, OsString)> = [
            ("HTTPS_PROXY", "http://proxy.example:8080"),
            ("http_proxy", "http://proxy.example:8080"),
            ("ALL_PROXY", "socks5://proxy.example:1080"),
            ("NO_PROXY", "*"),
            ("FREEFALL_UPDATE_TEST_FEED", "http://127.0.0.1:1"),
            ("FREEFALL_UPDATE_TEST_KEYS", r"C:\keys.json"),
            ("OPENAI_API_KEY", "sk-secret"),
            ("FREEFALL_OWNER_TOKEN", "t"),
            ("SSLKEYLOGFILE", r"C:\keys.log"),
            ("LOCALAPPDATA", r"C:\Users\a\AppData\Local"),
        ]
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
        let env = crate::brainhost::helper_env(base, &freefall_windows::win::system_dirs());
        let names: Vec<String> = env.iter().map(|(k, _)| k.to_string_lossy().to_uppercase()).collect();
        for gone in [
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "FREEFALL_UPDATE_TEST_FEED",
            "FREEFALL_UPDATE_TEST_KEYS",
            "OPENAI_API_KEY",
            "FREEFALL_OWNER_TOKEN",
            "SSLKEYLOGFILE",
        ] {
            assert!(!names.iter().any(|n| n == gone), "{gone} reached the update command");
        }
        assert!(names.iter().any(|n| n == "LOCALAPPDATA"));
    }

    #[cfg(windows)]
    #[test]
    fn sha256_streams_like_the_known_answers() {
        let (h, n) = hash_reader(&mut &b"abc"[..], 3).unwrap();
        assert_eq!(
            (h.as_str(), n),
            ("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", 3)
        );
        let (h, _) = hash_reader(&mut &b""[..], 0).unwrap();
        assert_eq!(h, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert!(hash_reader(&mut &b"abcd"[..], 3).is_err(), "past the size cap");
    }

    /// The installer starts only from a folder that only this user and the
    /// system can change, and only when the held file still matches.
    #[cfg(windows)]
    #[test]
    fn the_install_check_holds_the_folder_and_rehashes_the_file() {
        let dir = std::env::temp_dir()
            .join(format!("heffy-upd-held-{}", std::process::id()))
            .join("updates");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        prepare_dir(&dir).unwrap();
        assert!(freefall_windows::trust::only_trusted_can_write(&dir));
        let data = b"an installer";
        let (sha, _) = hash_reader(&mut &data[..], 100).unwrap();
        let s = Staged {
            version: "0.3.0".into(),
            name: "Heffy-windows-x64.msi".into(),
            sha256: sha,
            size: data.len() as u64,
            notes_url: String::new(),
        };
        std::fs::write(dir.join(&s.name), data).unwrap();
        let held = verify_held(&dir, &s).expect("a matching file in a private folder");
        // While held, nobody can change, rename or delete it.
        assert!(std::fs::OpenOptions::new().write(true).open(dir.join(&s.name)).is_err());
        assert!(std::fs::rename(dir.join(&s.name), dir.join("other.msi")).is_err());
        assert!(std::fs::remove_file(dir.join(&s.name)).is_err());
        // Others may still read it (msiexec does).
        assert!(std::fs::File::open(dir.join(&s.name)).is_ok());
        drop(held);
        // A changed file (same size) is refused.
        std::fs::write(dir.join(&s.name), b"AN INSTALLER").unwrap();
        assert!(verify_held(&dir, &s).unwrap_err().contains("no longer matches"));
        // A bigger one too, before it is read to the end.
        std::fs::write(dir.join(&s.name), b"an installer, and more").unwrap();
        assert!(verify_held(&dir, &s).is_err());
        // A folder others can write: refused before anything is read.
        std::fs::write(dir.join(&s.name), data).unwrap();
        let open = dir.parent().unwrap().join("open");
        std::fs::create_dir_all(&open).unwrap();
        std::fs::write(open.join(&s.name), data).unwrap();
        let st = std::process::Command::new("icacls")
            .arg(&open)
            .args(["/grant", "*S-1-1-0:(OI)(CI)M"])
            .output()
            .unwrap();
        assert!(st.status.success());
        assert!(verify_held(&open, &s).unwrap_err().contains("other accounts"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod page_tests {
    use crate::contracts::UiAction;

    /// What ui/app.js posts for updates.
    #[test]
    fn the_pages_update_messages_parse() {
        let p = |s: &str| serde_json::from_str::<UiAction>(s).unwrap();
        assert_eq!(p(r#"{"type":"check_updates"}"#), UiAction::CheckUpdates);
        assert_eq!(p(r#"{"type":"restart_to_update"}"#), UiAction::RestartToUpdate);
        assert_eq!(
            p(r#"{"type":"update_notice","keep":false}"#),
            UiAction::UpdateNotice { keep: false }
        );
        assert_eq!(p(r#"{"type":"update_notice_shown"}"#), UiAction::UpdateNoticeShown);
    }
}
