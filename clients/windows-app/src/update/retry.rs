//! Error classes, bounded retry and the per-stage result file for updates.
//!
//! A short network hiccup or a GitHub rate limit must not end in a vague
//! failure. The update worker retries only the failures a retry can fix —
//! [`ErrorClass::Offline`], [`ErrorClass::RateLimited`] (respecting the
//! server's `Retry-After`), [`ErrorClass::Timeout`] and
//! [`ErrorClass::HttpServer`] — three attempts, the backoff growing 2 s, 8 s
//! and 30 s, with jitter. A hash, size or signature failure is never retried.
//!
//! The controller then writes one record per stage to
//! `%LOCALAPPDATA%\Heffy\update-result.json` through
//! [`record_update_result`], and the panel shows one next action chosen by
//! [`action_for`].

use std::path::Path;
use std::time::Duration;

use serde::Serialize;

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
/// 2 s, 8 s, 30 s: the backoff before each retry (the last is also the cap).
pub const BACKOFF_SECS: [u64; 3] = [2, 8, 30];
/// A server that asks to wait longer is still only waited for this long, so a
/// daily check never hangs on a huge `Retry-After`.
pub const MAX_WAIT: Duration = Duration::from_secs(30);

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

/// The `Retry-After` seconds the brain reported in its last JSON line, if any.
pub fn retry_after_of(stdout: &str) -> Option<u64> {
    let line = stdout.lines().rev().map(str::trim).find(|l| l.starts_with('{'))?;
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    v.get("retry_after")?.as_u64()
}

/// One failed attempt, as [`retry`] reports it.
#[derive(Clone, Debug)]
pub struct Failure {
    pub class: ErrorClass,
    /// The `Retry-After` the server sent, in seconds, if any.
    pub retry_after: Option<u64>,
    pub message: String,
}

/// Run `op` up to [`ATTEMPTS`] times. After a transient failure the loop
/// waits the backoff for that attempt (2 s, then 8 s), at least `retry_after`
/// and at most [`MAX_WAIT`], through `sleep`; a non-transient failure returns
/// at once. Returns the first success or the last failure.
pub fn retry<T>(
    mut op: impl FnMut(usize) -> Result<T, Failure>,
    sleep: &mut dyn FnMut(Duration),
) -> Result<T, Failure> {
    let mut last = Failure {
        class: ErrorClass::Other,
        retry_after: None,
        message: String::new(),
    };
    // One backoff before each retry; after the last attempt there is none.
    let mut backoffs = BACKOFF_SECS.iter();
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
                    if let Some(&backoff) = backoffs.next() {
                        let mut wait = Duration::from_secs(backoff);
                        if let Some(ra) = last.retry_after {
                            wait = wait.max(Duration::from_secs(ra));
                        }
                        wait = wait.min(MAX_WAIT);
                        sleep(wait);
                    }
                }
            }
        }
    }
    Err(last)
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
    pub at: f64,
}

/// Seconds since the Unix epoch, for the result file's `at` field.
pub fn now_unix() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Write one stage's result to `local_dir\update-result.json`, replacing
/// whatever was there. The file is for the diagnostics export and the next
/// task; a failure to write is reported to the caller, never fatal to the
/// update itself. `error_class` is omitted from the file when `ok` is true.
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
    map.insert("at".into(), a.at.into());
    let text = serde_json::to_vec(&serde_json::Value::Object(map)).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(local_dir).map_err(|e| e.to_string())?;
    let path = local_dir.join(RESULT_FILE);
    let tmp = local_dir.join(format!("{RESULT_FILE}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, &text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(())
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
