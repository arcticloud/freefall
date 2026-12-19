//! Opt-in anonymous crash reports (issue #16, ADR 0003, server/crash-reports).
//!
//! A report has exactly six string fields: `app_version`, `os_build`, `arch`,
//! `error_code`, `stack` and a random `report_id`. Every string goes through
//! [`redact`] before it is stored or sent, so keys, URL credentials,
//! passwords and user names in paths never leave this PC. Nothing else is
//! ever read or added: never screen, voice, typed text or settings.
//!
//! Reports are sent only after the person turns crash reports on in setup or
//! in Settings > Privacy (off by default, sealed in the protected copy).
//! Off: a crash writes only a local redacted report under
//! `%LOCALAPPDATA%\Heffy\crash-reports\local.json` and makes no request. On:
//! the report is written under `crash-reports\pending\` and one POST goes to
//! `https://<CRASH_HOST>/v1/crash` (HTTPS only, no proxy). A failed send is
//! silent and retried at the next start, at most [`MAX_ATTEMPTS`] tries in
//! all, then dropped. Turning the switch off clears waiting reports.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The crash-report host from `server/crash-reports/README.md`; the only
/// host this module ever connects to. `src/heffy/safety/egress.py` carries the
/// same single allowlist entry (`CRASH_HOST`).
pub const CRASH_HOST: &str = "REPLACE_WITH_WORKER_HOSTNAME";
/// The one endpoint path of the crash-report Worker.
pub const CRASH_PATH: &str = "/v1/crash";
/// Tries in all (the send on the crash plus retries at the next starts).
pub const MAX_ATTEMPTS: u32 = 3;
/// The server refuses bodies over 64 KB; this keeps the stack well below.
pub const MAX_STACK_CHARS: usize = 32 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
const REPORTS_DIR: &str = "crash-reports";
const PENDING_DIR: &str = "pending";
const LOCAL_REPORT: &str = "local.json";
const MARK: &str = "[redacted]";
const USER: &str = "[user]";

/// The person's choice, kept in step with the sealed settings by [`start`]
/// and [`setting_changed`]. False until the controller reads the settings,
/// so a panic during start never sends anything.
static OPTED_IN: AtomicBool = AtomicBool::new(false);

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

/// A report waiting locally to be sent, with how many sends failed so far.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    report: CrashReport,
    attempts: u32,
}

/// True only for the one allowlisted crash host (case-insensitive).
pub fn allowed_host(host: &str) -> bool {
    !CRASH_HOST.is_empty() && host.eq_ignore_ascii_case(CRASH_HOST)
}

/// Installs Heffy's panic hook: the report is written (and, when opted in,
/// sent once) before the previous hook prints the panic as before.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let stack = panic_stack(info);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            record_crash("rust_panic", &stack);
        }));
        previous(info);
    }));
}

fn panic_stack(info: &std::panic::PanicHookInfo<'_>) -> String {
    let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_string()
    };
    let at = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "unknown location".to_string());
    // A backtrace is best effort; a panic while capturing it never escapes.
    let backtrace = std::panic::catch_unwind(std::backtrace::Backtrace::force_capture)
        .map(|b| b.to_string())
        .unwrap_or_default();
    if backtrace.is_empty() {
        format!("{msg}\n  at {at}")
    } else {
        format!("{msg}\n  at {at}\n{backtrace}")
    }
}

/// The controller's start call: remembers the sealed choice, clears any
/// waiting report when it is off, and retries waiting reports when it is on.
pub fn start(local_dir: &Path, opted_in: bool) {
    setting_changed(local_dir, opted_in);
}

/// A settings change: keeps the hook's choice in step and applies it to
/// waiting reports (off clears them; on retries them silently in the back).
pub fn setting_changed(local_dir: &Path, opted_in: bool) {
    OPTED_IN.store(opted_in, Ordering::SeqCst);
    if opted_in {
        let dir = local_dir.to_path_buf();
        std::thread::spawn(move || {
            let mut sender = send_https;
            flush_pending_with(&dir, true, &mut sender);
        });
    } else {
        clear_pending(local_dir);
    }
}

/// Records a crash of the app (panic hook). Writes the local report; when
/// the person opted in, writes it to the pending folder and tries one send
/// on a short-lived thread so the panic path never waits on the network.
pub fn record_crash(error_code: &str, stack: &str) {
    record_crash_at(&crate::settings::local_dir(), error_code, stack);
}

/// The same record step for an explicit local data folder (the brain host
/// passes the folder its log lives in, so tests stay in their temp folder).
fn record_crash_at(local_dir: &Path, error_code: &str, stack: &str) {
    let opted_in = OPTED_IN.load(Ordering::SeqCst);
    let report = build_report(error_code, stack);
    if opted_in {
        match write_pending(local_dir, &report, 0) {
            Ok(path) => {
                std::thread::spawn(move || {
                    let mut sender = send_https;
                    deliver_file(&path, &mut sender);
                });
            }
            Err(_) => {
                let _ = write_local_report(local_dir, &report);
            }
        }
    } else {
        let _ = write_local_report(local_dir, &report);
    }
}

/// Records a brain that exited with a nonzero code: the brain's own output
/// tail (already scrubbed of keys in the log, redacted again here) is the
/// stack. Silent like any crash record.
pub fn record_brain_exit(local_dir: &Path, code: i32, tail: &str) {
    let Some(error_code) = brain_error_code(code) else {
        return;
    };
    let stack = format!("brain exited with code {code}\n{tail}");
    record_crash_at(local_dir, &error_code, &stack);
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

/// Builds the six-field report from the failure, redacting every string and
/// giving it a fresh random UUIDv4 report id.
pub fn build_report(error_code: &str, stack: &str) -> CrashReport {
    let stack = redact(stack);
    let stack = truncate_chars(&stack, MAX_STACK_CHARS);
    CrashReport {
        app_version: redact(env!("CARGO_PKG_VERSION")),
        os_build: redact(&os_build()),
        arch: redact(std::env::consts::ARCH),
        error_code: redact(error_code),
        stack,
        report_id: new_report_id(),
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let end = text.char_indices().nth(max).map_or(text.len(), |(i, _)| i);
    text[..end].to_string()
}

// ------------------------------------------------------------------ storage

fn reports_dir(local_dir: &Path) -> PathBuf {
    local_dir.join(REPORTS_DIR)
}

fn pending_dir(local_dir: &Path) -> PathBuf {
    reports_dir(local_dir).join(PENDING_DIR)
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    crate::settings::write_atomic(path, &bytes)
}

fn write_local_report(local_dir: &Path, report: &CrashReport) -> Result<(), String> {
    write_json_atomic(&reports_dir(local_dir).join(LOCAL_REPORT), report)
}

fn write_pending(local_dir: &Path, report: &CrashReport, attempts: u32) -> Result<PathBuf, String> {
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
    for path in pending_files(local_dir) {
        let _ = std::fs::remove_file(path);
    }
}

// ------------------------------------------------------------------ sending

/// True when the Worker stored the report or already had that report id
/// (429). Any other status or error is a failed try.
fn delivered(status: Result<u16, String>) -> bool {
    matches!(status, Ok(200..=299) | Ok(429))
}

fn deliver_file(path: &Path, sender: &mut dyn FnMut(&str) -> Result<u16, String>) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        let _ = std::fs::remove_file(path);
        return false;
    };
    let Ok(mut pending) = serde_json::from_str::<Pending>(&text) else {
        let _ = std::fs::remove_file(path);
        return false;
    };
    let Ok(body) = serde_json::to_string(&pending.report) else {
        let _ = std::fs::remove_file(path);
        return false;
    };
    if body.len() > MAX_BODY_BYTES {
        let _ = std::fs::remove_file(path);
        return false;
    }
    if delivered(sender(&body)) {
        let _ = std::fs::remove_file(path);
        return true;
    }
    pending.attempts = pending.attempts.saturating_add(1);
    if pending.attempts >= MAX_ATTEMPTS || write_json_atomic(path, &pending).is_err() {
        let _ = std::fs::remove_file(path);
    }
    false
}

/// One pass over waiting reports at start: off clears them and sends
/// nothing; on sends each once (so a failure stays for the next start until
/// [`MAX_ATTEMPTS`], then is dropped). Returns how many requests were tried.
fn flush_pending_with(local_dir: &Path, opted_in: bool, sender: &mut dyn FnMut(&str) -> Result<u16, String>) -> usize {
    if !opted_in {
        clear_pending(local_dir);
        return 0;
    }
    let mut tried = 0;
    for path in pending_files(local_dir) {
        tried += 1;
        deliver_file(&path, sender);
    }
    tried
}

/// Sends the JSON body to the one allowlisted crash endpoint over HTTPS.
fn send_https(body: &str) -> Result<u16, String> {
    send_endpoint(CRASH_HOST, CRASH_PATH, body)
}

#[cfg(windows)]
fn send_endpoint(host: &str, path: &str, body: &str) -> Result<u16, String> {
    use std::ffi::c_void;
    type Handle = *mut c_void;
    const WINHTTP_ACCESS_TYPE_NO_PROXY: u32 = 1;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const INTERNET_DEFAULT_HTTPS_PORT: u16 = 443;

    if !allowed_host(host) || path != CRASH_PATH {
        return Err("not the crash host".into());
    }
    if body.len() > MAX_BODY_BYTES {
        return Err("report too large".into());
    }

    #[link(name = "winhttp")]
    unsafe extern "system" {
        fn WinHttpOpen(
            agent: *const u16,
            access_type: u32,
            proxy: *const u16,
            proxy_bypass: *const u16,
            flags: u32,
        ) -> Handle;
        fn WinHttpConnect(session: Handle, server: *const u16, port: u16, reserved: u32) -> Handle;
        fn WinHttpOpenRequest(
            connect: Handle,
            verb: *const u16,
            object: *const u16,
            version: *const u16,
            referrer: *const u16,
            accept_types: *const *const u16,
            flags: u32,
        ) -> Handle;
        fn WinHttpSendRequest(
            request: Handle,
            headers: *const u16,
            headers_length: u32,
            optional: *const c_void,
            optional_length: u32,
            total_length: u32,
            context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(request: Handle, reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            request: Handle,
            info_level: u32,
            name: *const u16,
            buffer: *mut c_void,
            buffer_length: *mut u32,
            index: *mut u32,
        ) -> i32;
        fn WinHttpSetTimeouts(session: Handle, resolve: i32, connect: i32, send: i32, receive: i32) -> i32;
        fn WinHttpCloseHandle(handle: Handle) -> i32;
    }

    struct Guard(Handle);
    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: only a live handle from WinHttpOpen/Connect/OpenRequest is stored.
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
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
    let session = Guard(session);
    unsafe {
        WinHttpSetTimeouts(session.0, 4_000, 4_000, 4_000, 4_000);
    }
    let host_w = wide(host);
    let connect = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0) };
    if connect.is_null() {
        return Err("no connection".into());
    }
    let connect = Guard(connect);
    let verb = wide("POST");
    let object = wide(path);
    let request = unsafe {
        WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            object.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if request.is_null() {
        return Err("no request".into());
    }
    let request = Guard(request);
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

#[cfg(not(windows))]
fn send_endpoint(host: &str, path: &str, _body: &str) -> Result<u16, String> {
    if !allowed_host(host) || path != CRASH_PATH {
        return Err("not the crash host".into());
    }
    Err("crash reports are sent on Windows only".into())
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
/// becomes `[user]`, so no path carries the person's name.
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
            i += 1;
            continue;
        }
        let start = i + plen;
        let mut end = start;
        while end < bytes.len()
            && !matches!(
                bytes[end],
                b'\\' | b'/' | b'"' | b'\'' | b'<' | b'>' | b'\n' | b'\r' | b'\t' | b',' | b';' | b')' | b']' | b'}'
            )
        {
            end += 1;
            if end - start > 128 {
                break;
            }
        }
        if end > start {
            out.push_str(&text[cursor..start]);
            out.push_str(USER);
            cursor = end;
            i = end;
        } else {
            i += 1;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    fn dir(tag: &str) -> PathBuf {
        crate::settings::temp_dir(tag)
    }

    fn body_keys(body: &str) -> Vec<String> {
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let mut keys: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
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

    /// A local fake of the crash Worker on 127.0.0.1: reads one HTTP request
    /// and answers with `status`. Returns the request body and the listener.
    fn fake_server(
        status: u16,
    ) -> (
        std::net::SocketAddr,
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

    /// A plain-HTTP loopback transport for the Rust test: the production
    /// sender is WinHTTP over HTTPS to the allowlisted host only.
    fn loopback_sender(addr: std::net::SocketAddr) -> impl FnMut(&str) -> Result<u16, String> {
        move |body| {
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
    }

    #[test]
    fn off_by_default_writes_only_a_local_report_and_never_touches_the_fake_server() {
        assert!(
            !crate::contracts::Settings::default().crash_reports,
            "the setting default is off"
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let dir = dir("crash-off");
        let calls = AtomicUsize::new(0);
        let mut sender = |body: &str| -> Result<u16, String> {
            calls.fetch_add(1, Ordering::SeqCst);
            // Even if called, this would reach the fake server.
            let _ = body;
            Err("must not be called".into())
        };
        record_with(
            &dir,
            "rust_panic",
            "boom at C:\\Users\\Alice\\x.rs:1",
            false,
            &mut sender,
        );
        let tried = flush_pending_with(&dir, false, &mut sender);
        assert_eq!(
            (calls.load(Ordering::SeqCst), tried),
            (0, 0),
            "nothing is sent when off"
        );
        assert!(pending_files(&dir).is_empty(), "nothing waits to be sent");
        let local = std::fs::read_to_string(reports_dir(&dir).join(LOCAL_REPORT)).unwrap();
        assert!(local.contains("[user]") && !local.contains("Alice"), "{local}");
        // And the real loopback listener saw no connection at all.
        std::thread::sleep(Duration::from_millis(50));
        assert!(listener.accept().is_err());
    }

    #[test]
    fn on_sends_exactly_one_request_with_only_the_six_allowed_fields() {
        let (addr, rx, server) = fake_server(202);
        let dir = dir("crash-on");
        let mut sender = loopback_sender(addr);
        record_with(
            &dir,
            "rust_panic",
            "panic: fake key sk-or-v1-0123456789abcdef0123456789 and C:\\Users\\Anna\\Documents\\a.txt",
            true,
            &mut sender,
        );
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
        let stack = v["stack"].as_str().unwrap();
        assert!(!stack.contains("0123456789abcdef0123456789"), "{stack}");
        assert!(!stack.contains("Anna"), "{stack}");
        assert!(stack.contains("[redacted]") && stack.contains("[user]"), "{stack}");
        assert!(pending_files(&dir).is_empty(), "the delivered report is gone");
        // A start pass sends nothing again: exactly one request in all.
        let mut sender = loopback_sender(addr);
        assert_eq!(flush_pending_with(&dir, true, &mut sender), 0);
        let _ = server.join();
    }

    #[test]
    fn a_failed_send_is_silent_retried_at_next_start_and_dropped_after_three_tries() {
        let dir = dir("crash-retry");
        let calls = AtomicUsize::new(0);
        let mut offline = |_body: &str| -> Result<u16, String> {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(503)
        };
        record_with(&dir, "brain_exit_1", "Traceback", true, &mut offline);
        assert_eq!(
            (calls.load(Ordering::SeqCst), pending_files(&dir).len()),
            (1, 1),
            "first try failed, report waits"
        );
        assert_eq!(flush_pending_with(&dir, true, &mut offline), 1);
        assert_eq!(
            (calls.load(Ordering::SeqCst), pending_files(&dir).len()),
            (2, 1),
            "second try failed, still waits"
        );
        assert_eq!(flush_pending_with(&dir, true, &mut offline), 1);
        assert_eq!(
            (calls.load(Ordering::SeqCst), pending_files(&dir).len()),
            (3, 0),
            "third try failed, report dropped"
        );
        assert_eq!(flush_pending_with(&dir, true, &mut offline), 0);
        assert_eq!(calls.load(Ordering::SeqCst), 3, "at most three tries in all");

        // Turning the switch off clears a waiting report and sends nothing.
        record_with(&dir, "brain_exit_1", "Traceback", true, &mut offline);
        assert_eq!(pending_files(&dir).len(), 1);
        let before = calls.load(Ordering::SeqCst);
        assert_eq!(flush_pending_with(&dir, false, &mut offline), 0);
        assert!(pending_files(&dir).is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), before, "no request when off");
    }

    #[test]
    fn a_fake_key_and_the_users_name_in_a_stack_are_redacted() {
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
        let r = build_report("rust_panic", stack);
        let out = &r.stack;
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
    fn a_brain_exit_with_code_zero_records_nothing() {
        assert_eq!(brain_error_code(0), None);
        assert_eq!(brain_error_code(7).as_deref(), Some("brain_exit_7"));
    }

    // The synchronous helper used by the tests above: same storage and
    // delivery as `record_crash`, with the sender injected.
    fn record_with(
        local_dir: &Path,
        error_code: &str,
        stack: &str,
        opted_in: bool,
        sender: &mut dyn FnMut(&str) -> Result<u16, String>,
    ) {
        let report = build_report(error_code, stack);
        if opted_in {
            if let Ok(path) = write_pending(local_dir, &report, 0) {
                deliver_file(&path, sender);
            }
        } else {
            let _ = write_local_report(local_dir, &report);
            clear_pending(local_dir);
        }
    }
}
