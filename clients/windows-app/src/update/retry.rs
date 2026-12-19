//! Error classes, bounded retry and the per-stage result file for updates.
//!
//! A short network hiccup or a GitHub rate limit must not end in a vague
//! failure. The update worker retries only the failures a retry can fix —
//! [`ErrorClass::Offline`], [`ErrorClass::RateLimited`] (deferring until the
//! server's `Retry-After` deadline), [`ErrorClass::Timeout`] and
//! [`ErrorClass::HttpServer`] — three attempts, the backoff growing 2 s, 8 s
//! and 30 s, with jitter. A hash, size or signature failure is never retried.
//!
//! The controller then writes one record per stage to
//! `%LOCALAPPDATA%\Heffy\update-result.json` through
//! [`record_update_result`], and the panel shows one next action chosen by
//! [`action_for`].

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use serde::Serialize;

use super::folder::create_new_file;

/// Why an update attempt failed. Only the transient classes are retried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorClass {
    /// The network could not be reached at all.
    Offline,
    /// GitHub (or a mirror) is limiting requests.
    RateLimited,
    /// The request did not answer in time.
    Timeout,
    /// The server answered with an error it might recover from (a 5xx, an
    /// unreadable answer).
    HttpServer,
    /// The signed manifest is not valid.
    BadManifest,
    /// The downloaded bytes do not match the signed SHA-256.
    HashMismatch,
    /// The downloaded bytes are not the signed size.
    SizeMismatch,
    /// The manifest is not signed by Heffy's update key.
    BadSignature,
    /// Windows' permission prompt was declined (the installer's 1602).
    UacDeclined,
    /// The installer itself failed to run.
    MsiFailed,
    /// Anything else: not a known failure, never retried.
    Other,
}

impl ErrorClass {
    /// The name written to `update-result.json` and shown in the report.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorClass::Offline => "offline",
            ErrorClass::RateLimited => "rate_limited",
            ErrorClass::Timeout => "timeout",
            ErrorClass::HttpServer => "http_server",
            ErrorClass::BadManifest => "bad_manifest",
            ErrorClass::HashMismatch => "hash_mismatch",
            ErrorClass::SizeMismatch => "size_mismatch",
            ErrorClass::BadSignature => "bad_signature",
            ErrorClass::UacDeclined => "uac_declined",
            ErrorClass::MsiFailed => "msi_failed",
            ErrorClass::Other => "other",
        }
    }

    /// The class a name (`error_class` in the brain's JSON answer, `kind` in
    /// its source) stands for. An unknown name is not guessed from the text.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "offline" => Self::Offline,
            "rate_limited" => Self::RateLimited,
            "timeout" => Self::Timeout,
            "http_server" => Self::HttpServer,
            "bad_manifest" => Self::BadManifest,
            "hash_mismatch" => Self::HashMismatch,
            "size_mismatch" => Self::SizeMismatch,
            "bad_signature" => Self::BadSignature,
            "uac_declined" => Self::UacDeclined,
            "msi_failed" => Self::MsiFailed,
            "other" => Self::Other,
            _ => return None,
        })
    }

    /// True for the failures a retry can fix.
    pub fn transient(self) -> bool {
        matches!(
            self,
            ErrorClass::Offline | ErrorClass::RateLimited | ErrorClass::Timeout | ErrorClass::HttpServer
        )
    }
}

/// One stage of the update flow, named in the result file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Check,
    Download,
    Verify,
    Install,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Check => "check",
            Stage::Download => "download",
            Stage::Verify => "verify",
            Stage::Install => "install",
        }
    }
}

/// The single next action the panel and Settings show after a stage ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The failure may clear on a re-check: try again.
    Retry,
    /// An ordinary answer (nothing to do): check again later.
    CheckAgain,
    /// This copy cannot install, or the signed update was refused as not
    /// genuine: the person goes to the releases page.
    OpenReleases,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Retry => "retry",
            Action::CheckAgain => "check_again",
            Action::OpenReleases => "open_releases",
        }
    }
}

/// Pick the one next action for an update view. `class` is the classified
/// error when the stage failed, `None` otherwise.
pub fn action_for(class: Option<ErrorClass>, can_install: bool, _message: &str) -> Action {
    match class {
        Some(ErrorClass::BadSignature) => Action::OpenReleases,
        Some(_) if !can_install => Action::OpenReleases,
        Some(_) => Action::Retry,
        None => Action::CheckAgain,
    }
}

/// Three attempts in total; the backoff before the second and third.
pub const ATTEMPTS: usize = 3;
/// 2 s, 8 s: the backoff before each retry. A server that says to wait longer
/// with `Retry-After` is waited for exactly as long as it asks — its deadline
/// is honoured in full, however long it is.
pub const BACKOFF_SECS: [u64; 2] = [2, 8];

/// Classify the brain's error text, or the worker's own error, into one of
/// the [`ErrorClass`] classes. The order matters: a content or signature
/// failure is terminal and is matched before the transient kinds.
pub fn classify(message: &str) -> ErrorClass {
    let m = message.to_lowercase();
    if m.contains("not signed") || m.contains("signature") {
        return ErrorClass::BadSignature;
    }
    if m.contains("sha-256") || m.contains("does not match the signed manifest") || m.contains("no longer matches") {
        return ErrorClass::HashMismatch;
    }
    if m.contains("larger than") || m.contains("stopped early") {
        return ErrorClass::SizeMismatch;
    }
    if m.contains("manifest is not valid") || m.contains("older version") || m.contains("go back to an older") {
        return ErrorClass::BadManifest;
    }
    if m.contains("limiting requests") || m.contains("try again in an hour") {
        return ErrorClass::RateLimited;
    }
    if m.contains("did not answer")
        || m.contains("timed out")
        || m.contains("did not finish in time")
        || m.contains("timeout")
    {
        return ErrorClass::Timeout;
    }
    if m.contains("could not reach")
        || m.contains("connection")
        || m.contains("secure connection")
        || m.contains("network")
    {
        return ErrorClass::Offline;
    }
    if m.contains("github answered") || m.contains("not readable") {
        return ErrorClass::HttpServer;
    }
    if m.contains("uac") || m.contains("1602") {
        return ErrorClass::UacDeclined;
    }
    if m.contains("msiexec") || m.contains("installer") {
        return ErrorClass::MsiFailed;
    }
    ErrorClass::Other
}

/// The structured error class the brain's last JSON line carries, if any.
/// The app retries by this class, never by guessing from the words again: a
/// 400 answer says "GitHub answered 400" but is not a server problem.
pub fn error_class_of(stdout: &str) -> Option<ErrorClass> {
    let line = stdout.lines().rev().map(str::trim).find(|l| l.starts_with('{'))?;
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    ErrorClass::from_name(v.get("error_class")?.as_str()?)
}

/// The `Retry-After` seconds the brain reported in its last JSON line, if any.
/// Seconds may be fractional; they are waited exactly, never rounded down.
pub fn retry_after_of(stdout: &str) -> Option<f64> {
    let line = stdout.lines().rev().map(str::trim).find(|l| l.starts_with('{'))?;
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let seconds = v.get("retry_after")?.as_f64()?;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds)
}

/// One failed attempt, as [`retry`] reports it.
#[derive(Clone, Debug)]
pub struct Failure {
    pub class: ErrorClass,
    /// The `Retry-After` the server sent, in seconds, if any.
    pub retry_after: Option<f64>,
    pub message: String,
}

/// Run `op` up to [`ATTEMPTS`] times. After a transient failure the loop
/// waits the backoff for that attempt (2 s, then 8 s), and a server's
/// `Retry-After` deadline in full when it is longer, through `sleep`; a
/// non-transient failure returns at once. Returns the first success or the
/// last failure.
pub fn retry<T>(
    mut op: impl FnMut(usize) -> Result<T, Failure>,
    sleep: &mut dyn FnMut(Duration),
) -> Result<T, Failure> {
    let mut last = Failure {
        class: ErrorClass::Other,
        retry_after: None,
        message: String::new(),
    };
    for attempt in 0..ATTEMPTS {
        match op(attempt) {
            Ok(v) => return Ok(v),
            Err(f) => {
                if !f.class.transient() {
                    return Err(f);
                }
                last = f;
                // No wait after the last attempt: the loop returns right after.
                if attempt + 1 < ATTEMPTS {
                    let mut wait = Duration::from_secs(BACKOFF_SECS[attempt.min(BACKOFF_SECS.len() - 1)]);
                    if let Some(ra) = last.retry_after
                        && let Ok(deadline) = Duration::try_from_secs_f64(ra)
                    {
                        wait = wait.max(deadline);
                    }
                    sleep(wait);
                }
            }
        }
    }
    Err(last)
}

/// One attempt of one stage, as [`retry`] reports it to the controller,
/// which writes it to the result file (see [`record_update_result`]).
#[derive(Clone, Debug, PartialEq)]
pub struct AttemptRecord {
    /// 1 for the first attempt of the stage, then 2, 3…
    pub attempt: usize,
    pub ok: bool,
    pub class: ErrorClass,
    pub message: String,
    /// The version the attempt is about, when it is known.
    pub version: String,
    /// When the attempt ended (Unix seconds).
    pub at: f64,
}

/// The result file, `%LOCALAPPDATA%\Heffy\update-result.json`.
pub const RESULT_FILE: &str = "update-result.json";

/// One stage's outcome, written by [`record_update_result`]. The format is
/// documented in `docs/releasing-updates.md`.
#[derive(Serialize)]
pub struct Attempt<'a> {
    pub stage: &'a str,
    pub attempt: usize,
    pub error_class: &'a str,
    pub ok: bool,
    pub message: String,
    pub current: String,
    pub version: String,
    pub started: f64,
    pub at: f64,
}

/// Seconds since the Unix epoch, for the result file's `at` field.
pub fn now_unix() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// The fields of a result record that are copied when an install outcome is
/// kept beside a later startup verification.
const RESULT_FIELDS: [&str; 10] = [
    "schema",
    "stage",
    "attempt",
    "ok",
    "error_class",
    "message",
    "current",
    "version",
    "started",
    "at",
];

fn only_install_record(v: &serde_json::Value) -> Option<serde_json::Value> {
    let obj = v.as_object()?;
    if obj.get("stage").and_then(|s| s.as_str()) != Some("install") {
        return None;
    }
    let mut kept = serde_json::Map::new();
    for k in RESULT_FIELDS {
        if let Some(val) = obj.get(k) {
            kept.insert(k.to_string(), val.clone());
        }
    }
    Some(serde_json::Value::Object(kept))
}

/// The install outcome in the existing result file, if it has one: a top-level
/// install record, or one already carried under `previous` by a verification.
/// Only the known result fields are kept, never arbitrary JSON from the file.
fn recorded_install(local_dir: &Path) -> Option<serde_json::Value> {
    let path = local_dir.join(RESULT_FILE);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let data = std::fs::read(&path).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&data).ok()?;
    match v.get("stage").and_then(|s| s.as_str()) {
        Some("install") => only_install_record(&v),
        Some("verify") => v.get("previous").and_then(only_install_record),
        _ => None,
    }
}

/// Write one stage's result to `local_dir\update-result.json`, replacing
/// whatever was there. A startup verification keeps a recorded install
/// outcome beside it under `previous`, so neither overwrites the other. The
/// file is for the diagnostics export and the next task; a failure to write
/// is reported to the caller, never fatal to the update itself. `error_class`
/// is omitted from the file when `ok` is true.
pub fn record_update_result(local_dir: &Path, a: &Attempt<'_>) -> Result<(), String> {
    let mut map = serde_json::Map::new();
    map.insert("schema".into(), 1.into());
    map.insert("stage".into(), a.stage.into());
    map.insert("attempt".into(), a.attempt.into());
    map.insert("ok".into(), a.ok.into());
    if !a.ok {
        map.insert("error_class".into(), a.error_class.into());
    }
    map.insert("message".into(), a.message.clone().into());
    map.insert("current".into(), a.current.clone().into());
    map.insert("version".into(), a.version.clone().into());
    map.insert("started".into(), a.started.into());
    map.insert("at".into(), a.at.into());
    if a.stage == "verify"
        && let Some(install) = recorded_install(local_dir)
    {
        map.insert("previous".into(), install);
    }
    let text = serde_json::to_vec(&serde_json::Value::Object(map)).map_err(|e| e.to_string())?;
    write_result_file(local_dir, &text)
}

/// Write the result file so that no link on the way, and no link in its
/// place, can send the write anywhere else: the folders from the drive down
/// to `local_dir` are opened and held themselves (no junction, no symlink,
/// none swapped while they are held, see [`super::Folder::open`]), and the
/// file is created under a fresh, exclusive name and then moved over the old
/// one — a link at the old name is replaced, never written through.
#[cfg(windows)]
fn write_result_file(local_dir: &Path, text: &[u8]) -> Result<(), String> {
    // The updates folder inside is created or held for this: opening it is
    // what walks and holds the whole chain. It is the same folder every
    // check creates; a record is never written while updates are off.
    let Some(_held) = super::Folder::open(local_dir, true).map_err(|e| e.to_string())? else {
        return Err("the updates folder is missing".into());
    };
    replace_new(&local_dir.join(RESULT_FILE), text)
}

/// The same write where no validated folder chain exists (other systems):
/// an exclusive new temporary file, then a rename over the old name.
#[cfg(not(windows))]
fn write_result_file(local_dir: &Path, text: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(local_dir).map_err(|e| e.to_string())?;
    replace_new(&local_dir.join(RESULT_FILE), text)
}

/// Create `path` from a fresh, exclusive name and move it over: the temp
/// name cannot be planted in advance (it fails when the name exists in any
/// form), and the rename replaces a link at `path` without following it.
fn replace_new(path: &Path, text: &[u8]) -> Result<(), String> {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = path.parent().unwrap_or(path);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(
        ".{}-{}-{n}.tmp",
        RESULT_FILE.trim_end_matches(".json"),
        std::process::id()
    ));
    let res = (|| {
        let mut f = create_new_file(&tmp).map_err(|e| e.to_string())?;
        f.write_all(text).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        drop(f);
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// A cheap xorshift seeded from the wall clock, for jitter. Not cryptographic.
fn jitter_unit() -> u64 {
    thread_local! {
        static STATE: std::cell::Cell<u64> = std::cell::Cell::new(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9E37_79B9_7F4A_7C15)
                | 1,
        );
    }
    STATE.with(|s| {
        let mut x = s.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        x
    })
}

/// Sleep `wait` plus a small random jitter (up to ~10%), so many Heffy copies
/// that failed together do not all retry at the same instant.
pub fn jittered_sleep(wait: Duration) {
    let nanos = wait.as_nanos().min(u128::from(u64::MAX)) as u64;
    let extra = nanos.saturating_mul(jitter_unit() % 11) / 100;
    std::thread::sleep(wait.saturating_add(Duration::from_nanos(extra)));
}
