//! Opt-in anonymous crash reports (issue #16, ADR 0003, server/crash-reports).
//!
//! A report has exactly six string fields: `app_version`, `os_build`, `arch`,
//! `error_code`, `stack` and a random `report_id`. The stack is made only of
//! sanitized stack frames (module path, symbol and optional offset), never a
//! panic message, brain output or any other raw text. Nothing else is ever
//! read or added: never screen, voice, typed text or settings.
//!
//! Reports are sent only after the person turns crash reports on in setup or
//! in Settings > Privacy (off by default, sealed in the protected copy).
//! Consent and the strict offline promise ("Keep it on this PC") are read
//! from the protected copy at dispatch. A single background queue thread
//! owns every send. Before a POST the attempt count is persisted, so a fatal
//! exit after a POST never loses it. Off: a crash writes only a local
//! redacted report under `%LOCALAPPDATA%\Heffy\crash-reports\local.json` and
//! makes no request. On: the report is written under `crash-reports\pending\`
//! and one POST goes to `https://<CRASH_HOST>/v1/crash` (HTTPS only, no
//! proxy, no redirects, TLS 1.2/1.3). A failed send is silent and retried at
//! the next start, at most [`MAX_ATTEMPTS`] tries in all, then dropped.
//! Turning the switch off clears waiting reports and stops any queued send.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};

/// The crash-report host from `server/crash-reports/README.md`; the only
/// host this module ever connects to. `src/heffy/safety/egress.py` carries the
/// same single allowlist entry (`CRASH_HOST`).
pub const CRASH_HOST: &str = "REPLACE_WITH_WORKER_HOSTNAME";
/// The one endpoint path of the crash-report Worker.
pub const CRASH_PATH: &str = "/v1/crash";
/// Tries in all (the send on the crash plus retries at the next starts).
pub const MAX_ATTEMPTS: u32 = 3;
/// The server refuses bodies over 64 KB; the serialized body stays under it.
pub const MAX_BODY_BYTES: usize = 64 * 1024;
/// Upper bound on stack frames in one report and on one frame's length.
pub const MAX_FRAMES: usize = 64;
pub const MAX_FRAME_CHARS: usize = 160;
const REPORTS_DIR: &str = "crash-reports";
const PENDING_DIR: &str = "pending";
const LOCAL_REPORT: &str = "local.json";
const MARK: &str = "[redacted]";
const USER: &str = "[user]";

/// One crash report: exactly the six fields the Worker accepts. Every value
/// is a string, there are no extras, and the struct denies unknown fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrashReport {
    pub app_version: String,
    pub os_build: String,
    pub arch: String,
    pub error_code: String,
    pub stack: String,
    pub report_id: String,
}

/// A report waiting locally to be sent, with how many tries were persisted so far.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    report: CrashReport,
    attempts: u32,
}

/// What the protected settings copy allows right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Consent {
    pub opted_in: bool,
    pub strict_offline: bool,
}

impl Consent {
    fn allowed(self) -> bool {
        self.opted_in && !self.strict_offline
    }
}

type TransportFn = Arc<dyn Fn(&str) -> Result<u16, String> + Send + Sync>;
type ConsentFn = Arc<dyn Fn() -> Consent + Send + Sync>;

#[derive(Clone)]
struct Runtime {
    transport: TransportFn,
    consent: ConsentFn,
}

/// Tests install a runtime here; production leaves it empty and uses the
/// sealed protected copy and the WinHTTP transport.
static RUNTIME_OVERRIDE: Mutex<Option<Runtime>> = Mutex::new(None);
static DEFAULT_RUNTIME: OnceLock<Runtime> = OnceLock::new();

fn runtime() -> Runtime {
    if let Some(r) = lock(&RUNTIME_OVERRIDE).clone() {
        return r;
    }
    DEFAULT_RUNTIME
        .get_or_init(|| Runtime {
            transport: Arc::new(send_https),
            consent: Arc::new(sealed_consent),
        })
        .clone()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Consent read at dispatch time from the protected copy in Credential
/// Manager. A missing or unreadable copy is off. "Keep it on this PC" blocks
/// crash-report uploads even when the switch says on.
fn sealed_consent() -> Consent {
    let stored = crate::seal::vault::read(crate::keys::KeyStore::new().service());
    match stored {
        crate::seal::Stored::Found(json) => match crate::seal::decode_copy(&json) {
            Ok(safety) => Consent {
                opted_in: safety.crash_reports,
                strict_offline: crate::controller::offline::on_this_pc(&safety.provider),
            },
            Err(_) => Consent {
                opted_in: false,
                strict_offline: true,
            },
        },
        _ => Consent {
            opted_in: false,
            strict_offline: true,
        },
    }
}

fn current_consent() -> Consent {
    (runtime().consent)()
}

/// True only for the one allowlisted crash host (case-insensitive).
pub fn allowed_host(host: &str) -> bool {
    !CRASH_HOST.is_empty() && host.eq_ignore_ascii_case(CRASH_HOST)
}

/// Installs Heffy's panic hook: the frame-only report is recorded before the
/// previous hook prints the panic as before. No panic message is recorded.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let frames = current_panic_frames();
            record_crash("rust_panic", &frames);
        }));
        previous(info);
    }));
}

fn current_panic_frames() -> Vec<String> {
    // A backtrace is best effort; a panic while capturing it never escapes.
    let text = std::panic::catch_unwind(|| std::backtrace::Backtrace::force_capture().to_string()).unwrap_or_default();
    frames_from_backtrace(&text)
}

/// Keeps only frame metadata lines (`<module>::<symbol>...`) from a Rust
/// backtrace. Message lines, source paths and locations are discarded.
pub fn frames_from_backtrace(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("at ") {
            continue;
        }
        let Some((number, rest)) = trimmed.split_once(": ") else {
            continue;
        };
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Some(frame) = sanitize_frame(rest) {
            if out.last().map(String::as_str) != Some(frame.as_str()) {
                out.push(frame);
            }
            if out.len() >= MAX_FRAMES {
                break;
            }
        }
    }
    out
}

/// A stack frame is module path + symbol (and an optional `+0x` offset):
/// ASCII identifier characters and `::`, never spaces, paths or quotes.
fn sanitize_frame(raw: &str) -> Option<String> {
    let redacted = redact(raw.trim());
    let cleaned: String = redacted
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "_:<>$.+&-".contains(*c))
        .take(MAX_FRAME_CHARS)
        .collect();
    if cleaned.len() < 3
        || !cleaned.contains("::")
        || !cleaned.bytes().any(|b| b.is_ascii_alphabetic())
        || !valid_frame_line(&cleaned)
    {
        return None;
    }
    Some(cleaned)
}

fn valid_frame_line(line: &str) -> bool {
    !line.is_empty()
        && line.len() <= MAX_FRAME_CHARS
        && line
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_:<>$.+&-".contains(&b))
        && line.contains("::")
        && line.bytes().any(|b| b.is_ascii_alphabetic())
        && redact(line) == line
}

/// The controller's start call: remembers the sealed choice, clears any
/// waiting report when it is off, and retries waiting reports when it is on.
pub fn start(local_dir: &Path, opted_in: bool) {
    if opted_in {
        wake_flush(local_dir);
    } else {
        clear_pending(local_dir);
    }
}

/// A settings change: off clears waiting reports at once; on wakes the one
/// queue thread to retry waiting reports. The decision to send is read
/// again from the protected copy at dispatch.
pub fn setting_changed(local_dir: &Path, opted_in: bool) {
    CONSENT_EPOCH.fetch_add(1, Ordering::SeqCst);
    if opted_in {
        wake_flush(local_dir);
    } else {
        clear_pending(local_dir);
    }
}

static CONSENT_EPOCH: AtomicU64 = AtomicU64::new(0);

fn wake_flush(local_dir: &Path) {
    submit(Job::Flush, Some(local_dir.to_path_buf()), false);
}

/// Records a crash of the app (panic hook). Writes the local report; when
/// the protected copy says opted in and not "Keep it on this PC", writes it
/// to the pending folder and sends it once through the one queue thread.
pub fn record_crash(error_code: &str, frames: &[String]) {
    record_crash_at(&crate::settings::local_dir(), error_code, frames);
}

/// The same record step for an explicit local data folder (the brain host
/// passes the folder its log lives in, so tests stay in their temp folder).
pub(crate) fn record_crash_at(local_dir: &Path, error_code: &str, frames: &[String]) {
    let report = build_report(error_code, frames);
    let consent = current_consent();
    if consent.allowed() {
        match write_pending(local_dir, &report, 0) {
            Ok(path) => submit(Job::Deliver, Some(path), true),
            Err(_) => {
                let _ = write_local_report(local_dir, &report);
            }
        }
    } else {
        let _ = write_local_report(local_dir, &report);
        clear_pending(local_dir);
    }
}

/// Records a brain that exited with a nonzero code. Only the error code and
/// one synthetic frame location are kept: the brain's output is never read
/// into a report.
pub fn record_brain_exit(local_dir: &Path, code: i32) {
    let Some(error_code) = brain_error_code(code) else {
        return;
    };
    let frame = format!("heffy_brain::process_exit+0x{:x}", code.unsigned_abs());
    record_crash_at(local_dir, &error_code, &[frame]);
}

fn brain_error_code(code: i32) -> Option<String> {
    if code == 0 {
        None
    } else if code > 0 {
        Some(format!("brain_exit_{code}"))
    } else {
        Some("brain_exit".into())
    }
}

/// Builds the six-field report from an error code and stack frames. Only
/// sanitized frames enter `stack`; every field is checked against the exact
/// schema the Worker and the dispatch validator accept.
pub fn build_report(error_code: &str, frames: &[String]) -> CrashReport {
    let mut stack_frames: Vec<String> = Vec::new();
    for frame in frames {
        if let Some(clean) = sanitize_frame(frame) {
            if stack_frames.last().map(String::as_str) != Some(clean.as_str()) {
                stack_frames.push(clean);
            }
            if stack_frames.len() >= MAX_FRAMES {
                break;
            }
        }
    }
    let report = CrashReport {
        app_version: clean_app_version(env!("CARGO_PKG_VERSION")),
        os_build: clean_os_build(&os_build()),
        arch: clean_arch(std::env::consts::ARCH),
        error_code: clean_error_code(error_code),
        stack: stack_frames.join("\n"),
        report_id: new_report_id(),
    };
    cap_report(report)
}

fn clean_app_version(v: &str) -> String {
    let cleaned: String = redact(v)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || ".+-".contains(*c))
        .take(32)
        .collect();
    if valid_version(&cleaned) {
        cleaned
    } else {
        "0.0.0".into()
    }
}

fn clean_os_build(v: &str) -> String {
    let cleaned: String = redact(v)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || ". ".contains(*c))
        .take(48)
        .collect();
    let trimmed = cleaned.trim().to_string();
    if valid_os_build(&trimmed) {
        trimmed
    } else {
        "Windows".into()
    }
}

fn clean_arch(v: &str) -> String {
    let cleaned: String = v
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "_/-".contains(*c))
        .take(16)
        .collect();
    if valid_arch(&cleaned) {
        cleaned
    } else {
        "unknown".into()
    }
}

fn clean_error_code(v: &str) -> String {
    let cleaned: String = v
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
        .take(64)
        .collect();
    if valid_error_code(&cleaned) {
        cleaned
    } else {
        "unknown".into()
    }
}

/// Keeps the serialized JSON body at or under [`MAX_BODY_BYTES`], counting
/// escaping and field overhead exactly, by dropping whole frames first.
fn cap_report(mut report: CrashReport) -> CrashReport {
    while serialized_len(&report) > MAX_BODY_BYTES {
        if let Some(cut) = report.stack.rfind('\n') {
            report.stack.truncate(cut);
        } else if report.stack.is_empty() {
            break;
        } else {
            let cut = report.stack.char_indices().next_back().map_or(0, |(i, _)| i);
            report.stack.truncate(cut);
        }
    }
    report
}

fn serialized_len(report: &CrashReport) -> usize {
    serde_json::to_string(report).map_or(usize::MAX, |s| s.len())
}

// ---------------------------------------------------------------- schema

fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 32
        && v.as_bytes()[0].is_ascii_digit()
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
        && v.bytes().any(|b| b == b'.')
}

fn valid_os_build(v: &str) -> bool {
    if v == "Windows" {
        return true;
    }
    if v.len() > 48 {
        return false;
    }
    let Some((ver, build)) = v.split_once(" build ") else {
        return false;
    };
    !ver.is_empty()
        && ver.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && ver.bytes().next().is_some_and(|b| b.is_ascii_digit())
        && !build.is_empty()
        && build.len() <= 10
        && build.bytes().all(|b| b.is_ascii_digit())
}

fn valid_arch(v: &str) -> bool {
    matches!(
        v,
        "x86_64"
            | "aarch64"
            | "x86"
            | "arm"
            | "riscv64"
            | "powerpc64"
            | "s390x"
            | "loongarch64"
            | "mips"
            | "mips64"
            | "unknown"
    )
}

fn valid_error_code(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.as_bytes()[0].is_ascii_lowercase()
        && v.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn valid_report_id(v: &str) -> bool {
    is_uuid_v4(v)
}

fn is_uuid_v4(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
        && b[14] == b'4'
        && matches!(b[19], b'8' | b'9' | b'a' | b'b')
}

fn valid_stack(stack: &str) -> bool {
    if stack.is_empty() {
        return true;
    }
    let lines: Vec<&str> = stack.lines().collect();
    !lines.is_empty()
        && lines.len() <= MAX_FRAMES
        && stack.len() <= MAX_FRAMES * (MAX_FRAME_CHARS + 1)
        && lines.iter().all(|l| valid_frame_line(l))
}

/// The exact report schema checked right before a queued report is sent.
pub fn valid_report(r: &CrashReport) -> bool {
    valid_version(&r.app_version)
        && r.app_version == redact(&r.app_version)
        && valid_os_build(&r.os_build)
        && r.os_build == redact(&r.os_build)
        && valid_arch(&r.arch)
        && valid_error_code(&r.error_code)
        && valid_report_id(&r.report_id)
        && valid_stack(&r.stack)
        && serialized_len(r) <= MAX_BODY_BYTES
}

// ------------------------------------------------------------------ storage

fn reports_dir(local_dir: &Path) -> PathBuf {
    local_dir.join(REPORTS_DIR)
}

fn pending_dir(local_dir: &Path) -> PathBuf {
    reports_dir(local_dir).join(PENDING_DIR)
}

/// Serializes queue mutation against revocation: clearing waiting reports,
/// persisting an attempt and creating a pending file never interleave.
static QUEUE_LOCK: Mutex<()> = Mutex::new(());

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    crate::settings::write_atomic(path, &bytes)
}

fn write_local_report(local_dir: &Path, report: &CrashReport) -> Result<(), String> {
    write_json_atomic(&reports_dir(local_dir).join(LOCAL_REPORT), report)
}

fn write_pending(local_dir: &Path, report: &CrashReport, attempts: u32) -> Result<PathBuf, String> {
    let _q = lock(&QUEUE_LOCK);
    let dir = pending_dir(local_dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.json", report.report_id));
    write_json_atomic(
        &path,
        &Pending {
            report: report.clone(),
            attempts,
        },
    )?;
    Ok(path)
}

fn pending_files(local_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(pending_dir(local_dir)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    files
}

/// Removes every waiting report; the local-only report is left alone.
pub fn clear_pending(local_dir: &Path) {
    let _q = lock(&QUEUE_LOCK);
    for path in pending_files(local_dir) {
        let _ = std::fs::remove_file(path);
    }
}

// ---------------------------------------------------------------- queue

#[derive(Clone, Copy)]
#[allow(dead_code)]
enum Job {
    Deliver,
    Flush,
    Barrier,
}

struct Task {
    job: Job,
    path: Option<PathBuf>,
    done: Option<Sender<()>>,
}

static WORKER: Mutex<Option<Sender<Task>>> = Mutex::new(None);

fn worker_sender() -> Option<Sender<Task>> {
    let mut worker = lock(&WORKER);
    if worker.is_none() {
        let (tx, rx) = std::sync::mpsc::channel::<Task>();
        let spawned = std::thread::Builder::new()
            .name("heffy-crash-reports".into())
            .spawn(move || {
                for task in rx {
                    match task.job {
                        Job::Deliver => {
                            if let Some(path) = task.path.as_deref() {
                                deliver_file(path);
                            }
                        }
                        Job::Flush => {
                            if let Some(dir) = task.path.as_deref() {
                                flush_dir(dir);
                            }
                        }
                        Job::Barrier => {}
                    }
                    if let Some(done) = task.done {
                        let _ = done.send(());
                    }
                }
            });
        if spawned.is_ok() {
            *worker = Some(tx);
        }
    }
    worker.clone()
}

/// The single queue owner: every send and every queue pass runs on this
/// one thread in submission order, so a report has only one sender.
fn submit(job: Job, path: Option<PathBuf>, wait: bool) {
    let (done, rx) = if wait {
        let (tx, rx) = std::sync::mpsc::channel();
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };
    let task = Task {
        job,
        path: path.clone(),
        done,
    };
    if let Some(tx) = worker_sender() {
        if tx.send(task).is_ok() {
            if let Some(rx) = rx {
                let _ = rx.recv_timeout(std::time::Duration::from_secs(20));
            }
            return;
        }
    }
    // Worker could not start: do the one job here, same rules.
    match job {
        Job::Deliver => {
            if let Some(path) = path.as_deref() {
                deliver_file(path);
            }
        }
        Job::Flush => {
            if let Some(dir) = path.as_deref() {
                flush_dir(dir);
            }
        }
        Job::Barrier => {}
    }
}

// ---------------------------------------------------------------- sending

/// True when the Worker stored the report or already had that report id
/// (429). Any other status or error is a failed try.
fn delivered(status: Result<u16, String>) -> bool {
    matches!(status, Ok(200..=299) | Ok(429))
}

fn flush_dir(local_dir: &Path) {
    if !current_consent().allowed() {
        clear_pending(local_dir);
        return;
    }
    for path in pending_files(local_dir) {
        deliver_file(&path);
    }
}

/// Sends one queued report if the protected copy still allows it and the
/// queued file matches the exact schema. The attempt count is written to
/// disk before the POST; nothing after the POST writes the queue file, so a
/// revoke that deleted it can never be undone by a failing or late worker.
fn deliver_file(path: &Path) -> bool {
    let body: String;
    let attempts: u32;
    {
        let _q = lock(&QUEUE_LOCK);
        if !current_consent().allowed() {
            let _ = std::fs::remove_file(path);
            return false;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            let _ = std::fs::remove_file(path);
            return false;
        };
        let Ok(mut pending) = serde_json::from_str::<Pending>(&text) else {
            let _ = std::fs::remove_file(path);
            return false;
        };
        if !valid_report(&pending.report) || pending.attempts >= MAX_ATTEMPTS {
            let _ = std::fs::remove_file(path);
            return false;
        }
        let Ok(serialized) = serde_json::to_string(&pending.report) else {
            let _ = std::fs::remove_file(path);
            return false;
        };
        if serialized.len() > MAX_BODY_BYTES {
            let _ = std::fs::remove_file(path);
            return false;
        }
        pending.attempts = pending.attempts.saturating_add(1);
        attempts = pending.attempts;
        // Persist the attempt BEFORE the request: a fatal exit during the
        // POST leaves this count on disk for the next start.
        if write_json_atomic(path, &pending).is_err() {
            let _ = std::fs::remove_file(path);
            return false;
        }
        body = serialized;
    }
    // Consent is read again at dispatch, right before the POST.
    if !current_consent().allowed() {
        let _q = lock(&QUEUE_LOCK);
        let _ = std::fs::remove_file(path);
        return false;
    }
    let transport = runtime().transport;
    let ok = delivered(transport(&body));
    if ok {
        let _q = lock(&QUEUE_LOCK);
        let _ = std::fs::remove_file(path);
        return true;
    }
    if attempts >= MAX_ATTEMPTS {
        let _q = lock(&QUEUE_LOCK);
        let _ = std::fs::remove_file(path);
    }
    false
}

/// Sends the JSON body to the one allowlisted crash endpoint over HTTPS.
fn send_https(body: &str) -> Result<u16, String> {
    send_endpoint(CRASH_HOST, CRASH_PATH, body)
}

#[cfg(windows)]
fn send_endpoint(host: &str, path: &str, body: &str) -> Result<u16, String> {
    if !allowed_host(host) || path != CRASH_PATH {
        return Err("not the crash host".into());
    }
    if body.len() > MAX_BODY_BYTES {
        return Err("report too large".into());
    }
    send_request(host, 443, true, path, body)
}

#[cfg(not(windows))]
fn send_endpoint(host: &str, path: &str, _body: &str) -> Result<u16, String> {
    if !allowed_host(host) || path != CRASH_PATH {
        return Err("not the crash host".into());
    }
    Err("crash reports are sent on Windows only".into())
}

#[cfg(windows)]
const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
#[cfg(windows)]
const WINHTTP_OPTION_REDIRECT_POLICY_NEVER: u32 = 0;
#[cfg(windows)]
const WINHTTP_OPTION_SECURE_PROTOCOLS: u32 = 84;
#[cfg(windows)]
const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2: u32 = 0x0000_0800;
#[cfg(windows)]
const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3: u32 = 0x0000_2000;
#[cfg(windows)]
const WINHTTP_ACCESS_TYPE_NO_PROXY: u32 = 1;
#[cfg(windows)]
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
#[cfg(windows)]
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
#[cfg(windows)]
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

#[cfg(windows)]
type WinHandle = *mut std::ffi::c_void;

#[cfg(windows)]
struct WinGuard(WinHandle);

#[cfg(windows)]
impl Drop for WinGuard {
    fn drop(&mut self) {
        #[link(name = "winhttp")]
        unsafe extern "system" {
            fn WinHttpCloseHandle(handle: WinHandle) -> i32;
        }
        if !self.0.is_null() {
            // SAFETY: only a live handle from WinHttpOpen/Connect/OpenRequest is stored.
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn require_option(result: i32) -> Result<(), String> {
    if result == 0 {
        Err("the connection policy could not be set".into())
    } else {
        Ok(())
    }
}

#[cfg(windows)]
unsafe fn apply_transport_policy(session: WinHandle) -> Result<(), String> {
    #[link(name = "winhttp")]
    unsafe extern "system" {
        fn WinHttpSetOption(handle: WinHandle, option: u32, buffer: *const std::ffi::c_void, length: u32) -> i32;
    }
    // No redirects: the single-host allowlist covers the request itself only.
    let redirect: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    let set_redirect = unsafe {
        WinHttpSetOption(
            session,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&redirect as *const u32).cast::<std::ffi::c_void>(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    require_option(set_redirect)?;
    // TLS 1.2 and 1.3 only, as strict as the other provider connections.
    let protocols: u32 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
    let set_tls = unsafe {
        WinHttpSetOption(
            session,
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            (&protocols as *const u32).cast::<std::ffi::c_void>(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    require_option(set_tls)
}

/// One WinHTTP POST to `host:port`. Production reaches it only through
/// `send_endpoint` with the allowlisted host and HTTPS; tests also use it for
/// a local plain-HTTP server to check the redirect policy on Windows.
#[cfg(windows)]
fn send_request(host: &str, port: u16, secure: bool, path: &str, body: &str) -> Result<u16, String> {
    use std::ffi::c_void;

    #[link(name = "winhttp")]
    unsafe extern "system" {
        fn WinHttpOpen(
            agent: *const u16,
            access_type: u32,
            proxy: *const u16,
            proxy_bypass: *const u16,
            flags: u32,
        ) -> WinHandle;
        fn WinHttpConnect(session: WinHandle, server: *const u16, port: u16, reserved: u32) -> WinHandle;
        fn WinHttpOpenRequest(
            connect: WinHandle,
            verb: *const u16,
            object: *const u16,
            version: *const u16,
            referrer: *const u16,
            accept_types: *const *const u16,
            flags: u32,
        ) -> WinHandle;
        fn WinHttpSendRequest(
            request: WinHandle,
            headers: *const u16,
            headers_length: u32,
            optional: *const c_void,
            optional_length: u32,
            total_length: u32,
            context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(request: WinHandle, reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            request: WinHandle,
            info_level: u32,
            name: *const u16,
            buffer: *mut c_void,
            buffer_length: *mut u32,
            index: *mut u32,
        ) -> i32;
        fn WinHttpSetTimeouts(session: WinHandle, resolve: i32, connect: i32, send: i32, receive: i32) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let agent = wide("Heffy-crash-report/1.0");
    // SAFETY: all pointers are valid wide strings or null as the API allows;
    // each handle is closed by Guard when it leaves scope.
    let session = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if session.is_null() {
        return Err("no HTTP session".into());
    }
    let session = WinGuard(session);
    unsafe {
        WinHttpSetTimeouts(session.0, 4_000, 4_000, 4_000, 4_000);
        apply_transport_policy(session.0)?;
    }
    let host_w = wide(host);
    let connect = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
    if connect.is_null() {
        return Err("no connection".into());
    }
    let connect = WinGuard(connect);
    let verb = wide("POST");
    let object = wide(path);
    let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
    let request = unsafe {
        WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            object.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            flags,
        )
    };
    if request.is_null() {
        return Err("no request".into());
    }
    let request = WinGuard(request);
    let headers = wide("Content-Type: application/json\r\n");
    let sent = unsafe {
        WinHttpSendRequest(
            request.0,
            headers.as_ptr(),
            u32::MAX,
            body.as_ptr().cast::<c_void>(),
            body.len() as u32,
            body.len() as u32,
            0,
        )
    };
    if sent == 0 {
        return Err("send failed".into());
    }
    let received = unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) };
    if received == 0 {
        return Err("no response".into());
    }
    let mut status: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    let queried = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&mut status as *mut u32).cast::<c_void>(),
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if queried == 0 {
        return Err("no status".into());
    }
    Ok(status as u16)
}

// --------------------------------------------------------------- randomness

fn new_report_id() -> String {
    let mut b = [0u8; 16];
    if !fill_random(&mut b) {
        // Never expected on Windows; still a valid, unique-enough UUIDv4.
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0u128, |d| d.as_nanos());
        let mix = t ^ ((std::process::id() as u128) << 64) ^ 0x9E37_79B9_7F4A_7C15u128;
        b = mix.to_le_bytes();
    }
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // RFC 4122 variant
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

#[cfg(windows)]
fn fill_random(buf: &mut [u8]) -> bool {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(alg: *mut std::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
    }
    // BCRYPT_USE_SYSTEM_PREFERRED_RNG = 2
    unsafe { BCryptGenRandom(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32, 2) == 0 }
}

#[cfg(not(windows))]
fn fill_random(buf: &mut [u8]) -> bool {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(buf))
        .is_ok()
}

#[cfg(windows)]
fn os_build() -> String {
    #[repr(C)]
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform_id: u32,
        csd: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
    }
    let mut info = OsVersionInfoW {
        size: std::mem::size_of::<OsVersionInfoW>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform_id: 0,
        csd: [0; 128],
    };
    // SAFETY: RtlGetVersion fills the fixed-size struct whose size is set.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status == 0 && info.build > 0 {
        format!("{}.{} build {}", info.major, info.minor, info.build)
    } else {
        "Windows".into()
    }
}

#[cfg(not(windows))]
fn os_build() -> String {
    "Windows".into()
}

// --------------------------------------------------------------- redaction

/// Scrubs `text` of configured key values, URL credentials, passwords,
/// key-shaped tokens, random-looking secrets and user names in file paths.
pub fn redact(text: &str) -> String {
    redact_with(text, &[])
}

fn env_secrets() -> Vec<String> {
    let mut out = Vec::new();
    for (name, value) in std::env::vars() {
        let upper = name.to_ascii_uppercase();
        if value.len() >= 8
            && (upper.ends_with("_API_KEY")
                || upper.ends_with("_KEY")
                || upper.ends_with("_TOKEN")
                || upper.ends_with("_SECRET"))
        {
            out.push(value);
        }
    }
    out
}

fn env_profile() -> Option<String> {
    for name in ["USERPROFILE", "HOME"] {
        if let Some(v) = std::env::var_os(name) {
            let s = v.to_string_lossy().trim_end_matches(['\\', '/']).to_string();
            if s.len() > 3 {
                return Some(s);
            }
        }
    }
    None
}

fn redact_with(text: &str, extra: &[String]) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut secrets: Vec<String> = env_secrets();
    secrets.extend(extra.iter().filter(|v| v.len() >= 8).cloned());
    if let Some(home) = env_profile() {
        secrets.push(home);
    }
    secrets.sort_by_key(|a| std::cmp::Reverse(a.len()));
    secrets.dedup();
    let mut out = text.to_string();
    for secret in &secrets {
        if out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), MARK);
        }
    }
    out = scrub_user_paths(&out);
    out = scrub_url_credentials(&out);
    out = replace_authorization(&out);
    out = replace_bearer_basic(&out);
    for (prefix, min) in [
        ("sk-", 8usize),
        ("xoxb-", 8),
        ("xoxp-", 8),
        ("xoxa-", 8),
        ("xoxr-", 8),
        ("xoxs-", 8),
        ("vck_", 16),
        ("gsk_", 16),
        ("AIza", 30),
        ("ghp_", 20),
        ("gho_", 20),
        ("github_pat_", 20),
    ] {
        out = replace_prefixed(&out, prefix, min, false);
    }
    out = replace_prefixed(&out, "eyJ", 20, true);
    for name in [
        "x-api-key",
        "x-goog-api-key",
        "api_key",
        "apikey",
        "api-key",
        "access_token",
        "access-token",
        "x-amz-signature",
        "sharedaccesssignature",
        "sharedaccesskey",
        "accountkey",
        "signature",
        "secret",
        "password",
        "passwd",
        "passcode",
        "pwd",
        "sig",
        "token",
    ] {
        out = scrub_assignment(&out, name, false);
    }
    out = scrub_assignment(&out, "key", true);
    out = scrub_long_runs(&out);
    out
}

fn find_ci(lower: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= lower.len() || lower.len() - from < needle.len() {
        return None;
    }
    lower[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// `C:\Users\<name>`, `C:/Users/<name>`, `/home/<name>`: the account name
/// becomes `[user]`, so no path carries the person's name. Scans and slices
/// on UTF-8 character boundaries, even for very long non-ASCII names.
fn scrub_user_paths(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &lb[i..];
        let (plen, ok) = if rest.starts_with(b"users\\") || rest.starts_with(b"users/") {
            (6usize, i == 0 || matches!(lb[i - 1], b':' | b'\\' | b'/'))
        } else if rest.starts_with(b"home\\") || rest.starts_with(b"home/") {
            (5usize, i > 0 && matches!(lb[i - 1], b'/' | b'\\'))
        } else {
            (0, false)
        };
        if plen == 0 || !ok {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let start = i + plen;
        let mut end = start;
        while end < bytes.len() {
            let b = bytes[end];
            if matches!(
                b,
                b'\\' | b'/' | b'"' | b'\'' | b'<' | b'>' | b'\n' | b'\r' | b'\t' | b',' | b';' | b')' | b']' | b'}'
            ) {
                break;
            }
            end += text[end..].chars().next().map_or(1, char::len_utf8);
        }
        if end > start {
            out.push_str(&text[cursor..start]);
            out.push_str(USER);
            cursor = end;
            i = end;
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// `scheme://user:password@host`: the credentials become `[redacted]`.
fn scrub_url_credentials(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut search = 0usize;
    while let Some(rel) = text[search..].find("://") {
        let scheme_end = search + rel;
        let host_start = scheme_end + 3;
        let mut end = host_start;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(
                bytes[end],
                b'"' | b'\'' | b'<' | b'>' | b')' | b'(' | b']' | b'[' | b',' | b';'
            )
        {
            end += 1;
        }
        if let Some(at_rel) = text[host_start..end].rfind('@') {
            let at = host_start + at_rel;
            if at > host_start {
                out.push_str(&text[cursor..host_start]);
                out.push_str(MARK);
                cursor = at;
            }
        }
        search = end.max(host_start);
    }
    out.push_str(&text[cursor..]);
    out
}

/// `Authorization: Bearer abc...`, `Authorization: <raw token>`.
fn replace_authorization(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut pos = 0usize;
    while let Some(at) = find_ci(lb, b"authorization", pos) {
        let after = at + "authorization".len();
        if after < bytes.len() && (bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_') {
            pos = after;
            continue;
        }
        let mut j = after;
        if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
            j += 1;
        }
        while j < bytes.len() && bytes[j] == b' ' {
            j += 1;
        }
        if j >= bytes.len() || !matches!(bytes[j], b':' | b'=') {
            pos = after;
            continue;
        }
        j += 1;
        while j < bytes.len() && (bytes[j] == b' ' || matches!(bytes[j], b'"' | b'\'')) {
            j += 1;
        }
        let mut val_start = j;
        // Keep a known scheme word ("Bearer", "Basic", ...) and scrub the token after it.
        let remaining = &lb[j..];
        for scheme in [
            b"bearer".as_slice(),
            b"basic",
            b"token",
            b"apikey",
            b"api-key",
            b"oauth",
            b"digest",
        ] {
            if remaining.starts_with(scheme) && j + scheme.len() < bytes.len() && bytes[j + scheme.len()] == b' ' {
                let mut k = j + scheme.len();
                while k < bytes.len() && bytes[k] == b' ' {
                    k += 1;
                }
                val_start = k;
                break;
            }
        }
        let mut end = val_start;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(
                bytes[end],
                b'"' | b'\'' | b',' | b';' | b'<' | b'>' | b'&' | b'}' | b')'
            )
        {
            end += 1;
        }
        if end > val_start && end - val_start >= 4 {
            out.push_str(&text[cursor..val_start]);
            out.push_str(MARK);
            cursor = end;
            pos = end;
        } else {
            pos = after;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// `Bearer <token>` and `Basic <token>` anywhere, keeping the scheme word.
fn replace_bearer_basic(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut pos = 0usize;
    while pos < bytes.len() {
        let hit = ["bearer ", "basic "]
            .iter()
            .filter_map(|p| find_ci(lb, p.as_bytes(), pos))
            .min();
        let Some(at) = hit else { break };
        let word_ok = at == 0 || !(lb[at - 1].is_ascii_alphanumeric() || lb[at - 1] == b'_');
        let scheme_len = if lb[at..].starts_with(b"bearer ") { 7 } else { 6 };
        let mut k = at + scheme_len;
        while k < bytes.len() && bytes[k] == b' ' {
            k += 1;
        }
        let start = k;
        while k < bytes.len()
            && (bytes[k].is_ascii_alphanumeric() || matches!(bytes[k], b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-'))
        {
            k += 1;
        }
        if word_ok && k - start >= 6 {
            out.push_str(&text[cursor..start]);
            out.push_str(MARK);
            cursor = k;
            pos = k;
        } else {
            pos = at + scheme_len;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// A token with a known key prefix (`sk-`, `xoxb-`, ...): scrubbed whole.
fn replace_prefixed(text: &str, prefix: &str, min_tail: usize, dots: bool) -> String {
    let lower = text.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let bytes = text.as_bytes();
    let needle = prefix.to_ascii_lowercase();
    let nb = needle.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut pos = 0usize;
    while let Some(at) = find_ci(lb, nb, pos) {
        let boundary = at == 0 || !(lb[at - 1].is_ascii_alphanumeric() || lb[at - 1] == b'_');
        let mut end = at + nb.len();
        while end < bytes.len()
            && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'-') || (dots && bytes[end] == b'.'))
        {
            end += 1;
        }
        if boundary && end - (at + nb.len()) >= min_tail {
            out.push_str(&text[cursor..at]);
            out.push_str(MARK);
            cursor = end;
            pos = end;
        } else {
            pos = at + nb.len();
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// `password=...`, `token: ...`, `api_key=...`, `?key=...`.
fn scrub_assignment(text: &str, name: &str, query_only: bool) -> String {
    let lower = text.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let bytes = text.as_bytes();
    let needle = name.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut pos = 0usize;
    while let Some(at) = find_ci(lb, needle, pos) {
        let prev_ok = if query_only {
            at > 0 && matches!(lb[at - 1], b'?' | b'&' | b';')
        } else {
            at == 0 || !(lb[at - 1].is_ascii_alphanumeric() || lb[at - 1] == b'_')
        };
        let mut j = at + needle.len();
        if j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
            pos = j;
            continue;
        }
        if !prev_ok {
            pos = j;
            continue;
        }
        if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
            j += 1;
        }
        while j < bytes.len() && bytes[j] == b' ' {
            j += 1;
        }
        if j >= bytes.len() || !matches!(bytes[j], b':' | b'=') {
            pos = at + needle.len();
            continue;
        }
        j += 1;
        while j < bytes.len() && (bytes[j] == b' ' || matches!(bytes[j], b'"' | b'\'')) {
            j += 1;
        }
        let start = j;
        let mut end = start;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(
                bytes[end],
                b'"' | b'\'' | b'&' | b',' | b';' | b'}' | b'<' | b'>' | b')' | b']'
            )
        {
            end += 1;
        }
        if end > start && end - start >= 4 {
            out.push_str(&text[cursor..start]);
            out.push_str(MARK);
            cursor = end;
            pos = end;
        } else {
            pos = at + needle.len();
        }
    }
    out.push_str(&text[cursor..]);
    out
}

fn looks_random(piece: &str) -> bool {
    if piece.len() < 16 {
        return false;
    }
    let digits = piece.bytes().filter(|b| b.is_ascii_digit()).count();
    let letters = piece.bytes().filter(|b| b.is_ascii_alphabetic()).count();
    if digits < 2 || letters < 2 {
        return false;
    }
    let mut seen = [false; 128];
    let mut distinct = 0usize;
    for b in piece.bytes() {
        let i = (b as usize) & 0x7f;
        if b.is_ascii_alphanumeric() && !seen[i] {
            seen[i] = true;
            distinct += 1;
        }
    }
    distinct >= 10
}

/// Long random-looking runs (a key with no known shape) and `****`-masked
/// keys are scrubbed; ordinary words, symbols and paths stay readable.
fn scrub_long_runs(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let is_run = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'*' | b'+' | b'/' | b'=' | b'-');
    while i < bytes.len() {
        if !is_run(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_run(bytes[i]) {
            i += 1;
        }
        let run = &text[start..i];
        if run.len() >= 16 && !run.contains("://") {
            let masked = run.contains("****") && run.bytes().any(|b| b.is_ascii_alphanumeric());
            let random = run.split(['-', '_', '*', '+', '/', '=']).any(looks_random);
            if masked || random {
                out.push_str(&text[cursor..start]);
                out.push_str(MARK);
                cursor = i;
            }
        }
    }
    out.push_str(&text[cursor..]);
    out
}

// -------------------------------------------------------------------- tests

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::MutexGuard;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    pub(crate) struct RuntimeGuard {
        _lock: MutexGuard<'static, ()>,
    }

    impl Drop for RuntimeGuard {
        fn drop(&mut self) {
            wait_idle();
            *lock(&RUNTIME_OVERRIDE) = None;
        }
    }

    pub(crate) fn install(
        transport: impl Fn(&str) -> Result<u16, String> + Send + Sync + 'static,
        consent: impl Fn() -> Consent + Send + Sync + 'static,
    ) -> RuntimeGuard {
        let test_lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        wait_idle();
        *lock(&RUNTIME_OVERRIDE) = Some(Runtime {
            transport: Arc::new(transport),
            consent: Arc::new(consent),
        });
        RuntimeGuard { _lock: test_lock }
    }

    pub(crate) fn wait_idle() {
        submit(Job::Barrier, None, true);
    }
}

#[cfg(test)]
mod tests {
    use super::test_support;
    use super::*;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn dir(tag: &str) -> PathBuf {
        crate::settings::temp_dir(tag)
    }

    fn frames(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    fn sample_frames() -> Vec<String> {
        frames(&["heffy_app::crash_report::tests::on_sends+0x1a", "heffy_app::main+0x42"])
    }

    fn body_keys(body: &str) -> Vec<String> {
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let mut keys: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    }

    fn consent(opted_in: bool, strict_offline: bool) -> Consent {
        Consent {
            opted_in,
            strict_offline,
        }
    }

    /// A local fake of the crash Worker on 127.0.0.1: reads one HTTP request
    /// and answers with `status`. Returns the request body and the listener.
    fn fake_server(
        status: u16,
    ) -> (
        SocketAddr,
        std::sync::mpsc::Receiver<(String, String)>,
        std::thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 1024];
                let mut header_end = None;
                let mut length = 0usize;
                loop {
                    let n = match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                        for line in head.lines() {
                            if let Some(v) = line.strip_prefix("content-length:") {
                                length = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && buf.len() >= end + length
                    {
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let body = header_end.map_or(String::new(), |end| String::from_utf8_lossy(&buf[end..]).to_string());
                let _ = tx.send((head, body));
                let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (addr, rx, handle)
    }

    /// Plain-HTTP loopback POST used as the injected transport in tests.
    fn loopback_post(addr: SocketAddr, body: &str) -> Result<u16, String> {
        let mut stream = TcpStream::connect(addr).map_err(|e| e.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .map_err(|e| e.to_string())?;
        let req = format!(
            "POST /v1/crash HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut resp = String::new();
        stream.read_to_string(&mut resp).map_err(|e| e.to_string())?;
        let status = resp
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or("no status line")?;
        Ok(status)
    }

    fn transport_to(addr: SocketAddr) -> impl Fn(&str) -> Result<u16, String> + Send + Sync + 'static {
        move |body: &str| loopback_post(addr, body)
    }

    #[test]
    fn off_by_default_writes_only_a_local_report_and_never_touches_the_fake_server() {
        assert!(
            !crate::contracts::Settings::default().crash_reports,
            "the setting default is off"
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let dir = dir("crash-off");
        let _rt = test_support::install(transport_to(addr), || consent(false, false));
        record_crash_at(&dir, "rust_panic", &sample_frames());
        assert!(pending_files(&dir).is_empty(), "nothing waits to be sent");
        let local = std::fs::read_to_string(reports_dir(&dir).join(LOCAL_REPORT)).unwrap();
        assert!(local.contains("heffy_app::crash_report"), "{local}");
        // A pending file left from an earlier session is cleared when off.
        let stale = build_report("rust_panic", &sample_frames());
        let path = write_pending(&dir, &stale, 0).unwrap();
        start(&dir, false);
        assert!(
            !path.exists() && pending_files(&dir).is_empty(),
            "off clears waiting reports"
        );
        std::thread::sleep(Duration::from_millis(50));
        assert!(listener.accept().is_err(), "the fake server saw no connection");
    }

    #[test]
    fn on_sends_exactly_one_request_with_only_the_six_allowed_fields() {
        let (addr, rx, server) = fake_server(202);
        let dir = dir("crash-on");
        let _rt = test_support::install(transport_to(addr), || consent(true, false));
        record_crash_at(&dir, "rust_panic", &sample_frames());
        let (_head, body) = rx.recv_timeout(Duration::from_secs(5)).expect("one request");
        assert_eq!(
            body_keys(&body),
            ["app_version", "arch", "error_code", "os_build", "report_id", "stack"],
            "exactly the six fields the Worker accepts"
        );
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["app_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(v["error_code"], "rust_panic");
        assert!(is_uuid_v4(v["report_id"].as_str().unwrap()), "{}", v["report_id"]);
        assert_eq!(
            v["stack"].as_str().unwrap(),
            "heffy_app::crash_report::tests::on_sends+0x1a\nheffy_app::main+0x42",
            "only frames are uploaded"
        );
        assert!(pending_files(&dir).is_empty(), "the delivered report is gone");
        // A start pass sends nothing again: exactly one request in all.
        let before = pending_files(&dir).len();
        start(&dir, true);
        test_support::wait_idle();
        assert_eq!(before, 0);
        let _ = server.join();
    }

    #[test]
    fn the_first_attempt_survives_a_fatal_exit_and_attempts_persist_before_sending() {
        if let Ok(dir) = std::env::var("HEFFY_CRASH_FATAL_CHILD") {
            let dir = PathBuf::from(dir);
            let _rt = test_support::install(
                |_body: &str| {
                    // Fatal exit while the POST is "in flight".
                    std::process::exit(17);
                },
                || consent(true, false),
            );
            record_crash_at(&dir, "rust_panic", &sample_frames());
            std::process::exit(0);
        }
        let dir = dir("crash-fatal-child");
        let exe = std::env::current_exe().unwrap();
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "crash_report::tests::the_first_attempt_survives_a_fatal_exit_and_attempts_persist_before_sending",
                "--nocapture",
            ])
            .env("HEFFY_CRASH_FATAL_CHILD", &dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(17), "the child exited during the POST");
        let files = pending_files(&dir);
        assert_eq!(files.len(), 1, "the pending report is still on disk");
        let pending: Pending = serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        assert_eq!(pending.attempts, 1, "the attempt was persisted before the POST");
        assert!(valid_report(&pending.report));
    }

    #[test]
    fn a_failed_send_is_silent_retried_at_next_start_and_dropped_after_three_tries() {
        let dir = dir("crash-retry");
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let _rt = test_support::install(
            move |_body: &str| {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(503)
            },
            || consent(true, false),
        );
        record_crash_at(&dir, "brain_exit_1", &sample_frames());
        assert_eq!(
            (calls.load(Ordering::SeqCst), pending_files(&dir).len()),
            (1, 1),
            "first try failed, report waits"
        );
        let attempts_on_disk = |dir: &Path| -> u32 {
            let p = &pending_files(dir)[0];
            serde_json::from_str::<Pending>(&std::fs::read_to_string(p).unwrap())
                .unwrap()
                .attempts
        };
        assert_eq!(attempts_on_disk(&dir), 1, "attempt persisted");
        start(&dir, true);
        test_support::wait_idle();
        assert_eq!(
            (calls.load(Ordering::SeqCst), pending_files(&dir).len()),
            (2, 1),
            "second try failed, still waits"
        );
        assert_eq!(attempts_on_disk(&dir), 2);
        start(&dir, true);
        test_support::wait_idle();
        assert_eq!(
            (calls.load(Ordering::SeqCst), pending_files(&dir).len()),
            (3, 0),
            "third try failed, report dropped"
        );
        start(&dir, true);
        test_support::wait_idle();
        assert_eq!(calls.load(Ordering::SeqCst), 3, "at most three tries in all");

        // Turning the switch off clears a waiting report and sends nothing.
        record_crash_at(&dir, "brain_exit_1", &sample_frames());
        assert_eq!(pending_files(&dir).len(), 1);
        let before = calls.load(Ordering::SeqCst);
        setting_changed(&dir, false);
        test_support::wait_idle();
        assert!(pending_files(&dir).is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), before, "no request when off");
    }

    #[test]
    fn one_queue_owner_sends_a_queued_report_once_even_with_two_start_passes() {
        let dir = dir("crash-one-owner");
        let report = build_report("rust_panic", &sample_frames());
        let path = write_pending(&dir, &report, 0).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let _rt = test_support::install(
            move |body: &str| {
                c.fetch_add(1, Ordering::SeqCst);
                let v: serde_json::Value = serde_json::from_str(body).unwrap();
                assert_eq!(v["report_id"], report_id_of(&report));
                Ok(202)
            },
            || consent(true, false),
        );
        start(&dir, true);
        start(&dir, true);
        test_support::wait_idle();
        assert!(!path.exists(), "delivered once and removed");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the single queue owner sent it once");
    }

    fn report_id_of(r: &CrashReport) -> &str {
        &r.report_id
    }

    #[test]
    fn opt_out_clears_waiting_and_a_worker_from_before_cannot_recreate_the_queue() {
        let dir = dir("crash-revoke-race");
        let state = Arc::new(Mutex::new(consent(true, false)));
        let st = state.clone();
        let entered = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let ent = entered.clone();
        let rel = release.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let _rt = test_support::install(
            move |_body: &str| {
                c.fetch_add(1, Ordering::SeqCst);
                {
                    let mut e = ent.0.lock().unwrap();
                    *e = true;
                    ent.1.notify_all();
                }
                let mut r = rel.0.lock().unwrap();
                while !*r {
                    r = rel.1.wait(r).unwrap();
                }
                Ok(503)
            },
            move || *st.lock().unwrap(),
        );
        let dir2 = dir.clone();
        let worker = std::thread::spawn(move || record_crash_at(&dir2, "rust_panic", &sample_frames()));
        {
            let mut e = entered.0.lock().unwrap();
            while !*e {
                e = entered.1.wait(e).unwrap();
            }
        }
        // Opt-out while the POST is in flight: protected copy says off, the
        // queue is cleared. The worker was started before revocation.
        *state.lock().unwrap() = consent(false, false);
        setting_changed(&dir, false);
        assert!(pending_files(&dir).is_empty(), "opt-out cleared the queue");
        {
            let mut r = release.0.lock().unwrap();
            *r = true;
            release.1.notify_all();
        }
        worker.join().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1, "only the request already in flight");
        assert!(
            pending_files(&dir).is_empty(),
            "the failing worker did not recreate the queue file"
        );
        // A new crash after opt-out writes only the local report.
        record_crash_at(&dir, "rust_panic", &sample_frames());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(pending_files(&dir).is_empty());
    }

    #[test]
    fn queued_reports_are_validated_before_sending_and_bad_ones_are_deleted() {
        let dir = dir("crash-validate");
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let _rt = test_support::install(
            move |_body: &str| {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(202)
            },
            || consent(true, false),
        );
        let good = build_report("rust_panic", &sample_frames());
        let write_raw = |tag: &str, value: serde_json::Value| -> PathBuf {
            let p = pending_dir(&dir).join(format!("{tag}.json"));
            std::fs::create_dir_all(pending_dir(&dir)).unwrap();
            std::fs::write(&p, serde_json::to_vec(&value).unwrap()).unwrap();
            p
        };
        let mut with_message = good.clone();
        with_message.stack = "thread 'main' panicked at supersecret user text".into();
        let p1 = write_raw("message", serde_json::json!({"report": with_message, "attempts": 0}));
        let mut with_key = good.clone();
        with_key.stack = "heffy::foo::sk-or-v1-0123456789abcdef".into();
        let p2 = write_raw("key", serde_json::json!({"report": with_key, "attempts": 0}));
        let mut bad_id = good.clone();
        bad_id.report_id = "not-a-uuid".into();
        let p3 = write_raw("id", serde_json::json!({"report": bad_id, "attempts": 0}));
        let mut extra = serde_json::to_value(&good).unwrap();
        extra
            .as_object_mut()
            .unwrap()
            .insert("typed_text".into(), serde_json::json!("hello"));
        let p4 = write_raw("extra", serde_json::json!({"report": extra, "attempts": 0}));
        let p5 = write_raw(
            "wrapper",
            serde_json::json!({"report": good, "attempts": 0, "extra": 1}),
        );
        let mut bad_arch = good.clone();
        bad_arch.arch = "C:\\Users\\Anna".into();
        let p6 = write_raw("arch", serde_json::json!({"report": bad_arch, "attempts": 0}));
        for p in [&p1, &p2, &p3, &p4, &p5, &p6] {
            assert!(p.exists());
        }
        start(&dir, true);
        test_support::wait_idle();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "invalid queued reports were never sent"
        );
        for p in [p1, p2, p3, p4, p5, p6] {
            assert!(!p.exists(), "{} was deleted", p.display());
        }
    }

    #[test]
    fn a_fake_key_and_the_users_name_in_text_are_redacted() {
        let stack = concat!(
            "thread 'main' panicked at src/x.rs:1:2\n",
            "key sk-or-v1-0123456789abcdef0123456789abcdef0123456789abcdef leaked\n",
            "openai sk-proj-abcdefghijklmnopqrstuvwx and gsk_abcdefghijklmnopqrstuvwx\n",
            "Authorization: Bearer abcdef1234567890\n",
            "x-api-key: supersecretvalue123\n",
            "https://bob:hunter2pass@proxy.example:8080/v1?api_key=anothersecret99&key=querysecret42\n",
            "password=hunter2 password: \"s3cr3t-pass\"\n",
            "at C:\\Users\\Anna Petrova\\AppData\\Roaming\\Heffy\\settings.json:14\n",
            "at /home/anna/.config/heffy.json:3\n",
            "long random token a1b2c3d4e5f6g7h8i9j0k1l2m3n4o5p6\n",
            "plain words: ModuleNotFoundError No module named 'heffy'\n"
        );
        let out = redact(stack);
        for secret in [
            "sk-or-v1",
            "sk-proj-abcdefghijklmnopqrstuvwx",
            "gsk_abcdefghijklmnopqrstuvwx",
            "abcdef1234567890",
            "supersecretvalue123",
            "hunter2pass",
            "anothersecret99",
            "querysecret42",
            "s3cr3t-pass",
            "Anna",
            "anna",
            "a1b2c3d4e5f6g7h8i9j0k1l2m3n4o5p6",
        ] {
            assert!(!out.contains(secret), "{secret} leaked in:\n{out}");
        }
        assert!(out.contains("[redacted]") && out.contains("[user]"), "{out}");
        assert!(
            out.contains("ModuleNotFoundError"),
            "plain error words stay readable: {out}"
        );
        assert!(out.contains("C:\\Users\\[user]\\AppData"), "{out}");
        assert!(out.contains("/home/[user]/"), "{out}");
        // Extra configured key values are scrubbed too.
        let extra = redact_with(
            "bearer value is my-custom-key-value-1234 here",
            &["my-custom-key-value-1234".into()],
        );
        assert!(!extra.contains("my-custom-key-value-1234"), "{extra}");
        assert!(extra.contains(MARK));
        // Frames built from messages, paths or keys keep only real frames.
        let r = build_report(
            "rust_panic",
            &frames(&[
                "thread 'main' panicked at secret message",
                "C:\\Users\\Anna\\x.rs:1",
                "sk-or-v1-0123456789abcdef0123456789",
                "heffy_app::main+0x1",
            ]),
        );
        assert_eq!(r.stack, "heffy_app::main+0x1");
        assert!(!r.stack.contains("Anna") && !r.stack.contains("secret") && !r.stack.contains("sk-"));
    }

    #[test]
    fn the_report_id_is_a_random_uuid_v4() {
        let a = new_report_id();
        let b = new_report_id();
        assert!(is_uuid_v4(&a) && is_uuid_v4(&b), "{a} {b}");
        assert_ne!(a, b);
    }

    #[test]
    fn only_the_one_crash_host_is_allowlisted() {
        assert!(allowed_host(CRASH_HOST));
        assert!(!allowed_host(""));
        assert!(!allowed_host("evil.example"));
        assert!(!allowed_host(&format!("{CRASH_HOST}.evil.example")));
        assert!(!allowed_host(&format!("sub.{CRASH_HOST}")));
        assert!(send_endpoint("evil.example", CRASH_PATH, "{}").is_err());
        assert!(send_endpoint(CRASH_HOST, "/other", "{}").is_err());
    }

    #[test]
    fn the_server_readme_names_the_same_host() {
        let readme = include_str!("../../../server/crash-reports/README.md");
        assert!(
            readme.contains(&format!("CRASH_HOST={CRASH_HOST}")),
            "the README and CRASH_HOST agree"
        );
    }

    #[test]
    fn a_brain_exit_with_code_zero_records_nothing_and_a_nonzero_exit_sends_only_frames() {
        assert_eq!(brain_error_code(0), None);
        assert_eq!(brain_error_code(7).as_deref(), Some("brain_exit_7"));
        let dir = dir("crash-brain-exit");
        let (addr, rx, server) = fake_server(202);
        let _rt = test_support::install(transport_to(addr), || consent(true, false));
        record_brain_exit(&dir, 0);
        assert!(reports_dir(&dir).join(LOCAL_REPORT).exists() == false);
        assert!(pending_files(&dir).is_empty());
        record_brain_exit(&dir, 7);
        let (_head, body) = rx.recv_timeout(Duration::from_secs(5)).expect("one request");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["error_code"], "brain_exit_7");
        assert_eq!(v["stack"], "heffy_brain::process_exit+0x7");
        let _ = server.join();
    }

    #[test]
    fn backtrace_parsing_keeps_frames_only_and_drops_messages_and_paths() {
        let text = concat!(
            "thread 'main' panicked at secret panic message: C:\\Users\\Anna\\x.rs\n",
            "   0: std::backtrace_rs::backtrace::libunwind::trace\n",
            "             at /rustc/abc/library/backtrace/src/lib.rs:117:9\n",
            "   1: heffy_app::crash_report::tests::backtrace+0x1a\n",
            "             at C:\\Users\\Anna\\work\\crash_report.rs:1:2\n",
            "   2: core::fmt::Debug::fmt\n",
            "   3: <unknown>\n",
            "   4: 0x7ff612345678\n"
        );
        let out = frames_from_backtrace(text);
        assert_eq!(
            out,
            vec![
                "std::backtrace_rs::backtrace::libunwind::trace",
                "heffy_app::crash_report::tests::backtrace+0x1a",
                "core::fmt::Debug::fmt",
            ]
        );
        assert!(
            !out.iter()
                .any(|f| f.contains("Anna") || f.contains("secret") || f.contains("panic"))
        );
    }

    #[test]
    fn a_huge_stack_is_capped_by_serialized_json_bytes_below_64_kib() {
        let huge: Vec<String> = (0..500)
            .map(|i| {
                format!(
                    "heffy_app::module_{i}::very_long_symbol_name_{}+0x{:x}",
                    "x".repeat(150),
                    i
                )
            })
            .collect();
        let r = build_report("rust_panic", &huge);
        let serialized = serde_json::to_string(&r).unwrap();
        assert!(serialized.len() <= MAX_BODY_BYTES, "body is {} bytes", serialized.len());
        assert!(valid_report(&r), "capped report is still valid");
        // And the capped report goes out instead of being deleted as oversized.
        let dir = dir("crash-cap");
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let _rt = test_support::install(
            move |body: &str| {
                assert!(body.len() <= MAX_BODY_BYTES);
                c.fetch_add(1, Ordering::SeqCst);
                Ok(202)
            },
            || consent(true, false),
        );
        let path = write_pending(&dir, &r, 0).unwrap();
        start(&dir, true);
        test_support::wait_idle();
        assert_eq!(calls.load(Ordering::SeqCst), 1, "capped report was sent");
        assert!(!path.exists());
    }

    #[test]
    fn strict_offline_keeps_crash_reports_on_this_pc() {
        let dir = dir("crash-offline");
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let _rt = test_support::install(
            move |_body: &str| {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(202)
            },
            || consent(true, true),
        );
        let stale = build_report("rust_panic", &sample_frames());
        let path = write_pending(&dir, &stale, 0).unwrap();
        record_crash_at(&dir, "rust_panic", &sample_frames());
        start(&dir, true);
        test_support::wait_idle();
        assert_eq!(calls.load(Ordering::SeqCst), 0, "strict offline blocks every upload");
        assert!(
            !path.exists() && pending_files(&dir).is_empty(),
            "nothing waits while offline"
        );
        assert!(
            reports_dir(&dir).join(LOCAL_REPORT).exists(),
            "the local report is kept"
        );
    }

    #[test]
    fn long_unicode_profile_paths_are_scrubbed_without_panicking_in_a_subprocess() {
        if std::env::var("HEFFY_CRASH_UNICODE_CHILD").is_ok() {
            // More than 128 UTF-8 bytes in the account name, so a byte cap
            // would have cut inside a character.
            let name = "Александра".repeat(12);
            let text = format!("at C:\\Users\\{name}\\AppData\\file.rs:1 and /home/{name}/.config/x");
            let out = redact(&text);
            assert!(out.contains("C:\\Users\\[user]\\AppData\\file.rs:1"), "{out}");
            assert!(out.contains("/home/[user]/.config/x"), "{out}");
            assert!(!out.contains("Александра"), "{out}");
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let out = std::process::Command::new(exe)
            .args([
                "--exact",
                "crash_report::tests::long_unicode_profile_paths_are_scrubbed_without_panicking_in_a_subprocess",
                "--nocapture",
            ])
            .env("HEFFY_CRASH_UNICODE_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "child failed: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_transport_disables_redirects_and_tls_failures_are_send_failures() {
        let reject = TcpListener::bind("127.0.0.1:0").unwrap();
        let reject_addr = reject.local_addr().unwrap();
        reject.set_nonblocking(true).unwrap();
        let redirector = TcpListener::bind("127.0.0.1:0").unwrap();
        let redirect_addr = redirector.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = redirector.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let reply = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{reject_addr}/v1/crash\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        let result = send_request("127.0.0.1", redirect_addr.port(), false, CRASH_PATH, "{}");
        let _ = handle.join();
        // The 302 is returned as the final response, never followed.
        assert_eq!(result, Ok(302), "the redirect was refused as the final response");
        std::thread::sleep(Duration::from_millis(80));
        assert!(reject.accept().is_err(), "the redirect target was never contacted");
        // A failed policy call is a send failure.
        assert!(require_option(0).is_err(), "WinHttpSetOption failure is a send failure");
        // A real WinHTTP session accepts the no-redirect and TLS policy.
        let session = open_test_session().expect("session opens with the policy");
        let _ = session;
    }

    #[cfg(windows)]
    fn open_test_session() -> Result<(), String> {
        #[link(name = "winhttp")]
        unsafe extern "system" {
            fn WinHttpOpen(
                agent: *const u16,
                access_type: u32,
                proxy: *const u16,
                proxy_bypass: *const u16,
                flags: u32,
            ) -> WinHandle;
        }
        let agent: Vec<u16> = "Heffy-crash-report/test"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let session = unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
        if session.is_null() {
            return Err("no session".into());
        }
        let guard = WinGuard(session);
        unsafe { apply_transport_policy(guard.0) }
    }
}
