//! `%LOCALAPPDATA%\Heffy\logs\app.log`: what the app did, one line each,
//! rotated to `app.1.log` past 5 MB. Callers never pass keys, screen text,
//! spoken text or typed requests (only their kind and size); a brain error
//! is its code and length, not its message (S7c). Every line goes through
//! the same key redaction as brain.log ([`set_secrets`]), whole keys and
//! pieces of them, short ones included.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const ROTATE_BYTES: u64 = 5 * 1024 * 1024;

struct Sink {
    path: PathBuf,
    file: Option<File>,
    size: u64,
}

static SINK: OnceLock<Mutex<Sink>> = OnceLock::new();
/// The key values and the owner token: never written here.
static SECRETS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The secrets every later line is redacted against (the keys handed to
/// the brain). Replaces the earlier list.
pub fn set_secrets(secrets: Vec<String>) {
    let list: Vec<String> = secrets.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    *SECRETS.lock().unwrap_or_else(|e| e.into_inner()) = list;
}

/// `line` as app.log may hold it: secrets redacted, one line.
pub fn clean(line: &str) -> String {
    let secrets = SECRETS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    crate::brainhost::redact(&line.replace(['\r', '\n'], " "), &secrets)
}

/// The kind of an error message for the log: its first word when that is
/// a code (`open_not_found: ...` -> `open_not_found`), and its length;
/// never the text, which can carry what the person asked or typed (S7c).
pub fn kind(message: &str) -> String {
    let n = message.chars().count();
    let t = message.trim();
    let head: String = t
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == '.')
        .collect();
    // A code is a word right before a colon (or the whole message), short.
    let code = head.len() <= 40 && matches!(t[head.len()..].chars().next(), None | Some(':'));
    if head.is_empty() || !code {
        format!("({n} characters)")
    } else {
        format!("{head} ({n} characters)")
    }
}

pub fn default_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Heffy")
        .join("logs")
        .join("app.log")
}

/// Opens the log (once per process; later calls keep the first path).
pub fn init(path: &Path) {
    let _ = SINK.get_or_init(|| {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut s = Sink {
            path: path.to_path_buf(),
            file: None,
            size: 0,
        };
        s.open();
        Mutex::new(s)
    });
}

impl Sink {
    fn open(&mut self) {
        self.file = OpenOptions::new().create(true).append(true).open(&self.path).ok();
        self.size = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
    }

    fn rotate(&mut self) {
        self.file = None;
        let old = self.path.with_file_name("app.1.log");
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&self.path, &old);
        self.open();
    }
}

pub fn log(line: &str) {
    let Some(sink) = SINK.get() else { return };
    let mut s = sink.lock().unwrap_or_else(|e| e.into_inner());
    let text = format!("{} {}\r\n", stamp(), clean(line));
    if s.size + text.len() as u64 > ROTATE_BYTES {
        s.rotate();
    }
    if let Some(f) = s.file.as_mut()
        && f.write_all(text.as_bytes()).is_ok()
    {
        s.size += text.len() as u64;
    }
}

/// UTC `2026-12-17T10:11:12.345Z`.
fn stamp() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil from days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        d.subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    /// S7c: what reaches app.log has no key, not even a short one or a
    /// piece of one, and a brain error is its code and size.
    #[test]
    fn lines_are_redacted_and_errors_are_codes() {
        super::set_secrets(vec!["sk-or-v1-0123456789abcdefABCDEF".into(), " pin7 ".into(), "".into()]);
        let l = super::clean("key sk-or-v1-0123456789abcdefABCDEF and 0123456789abcdefAB and pin7\nnext");
        assert!(!l.contains("0123456789abcdef") && !l.contains("pin7"), "{l}");
        assert!(l.contains("[redacted]") && !l.contains('\n'), "{l}");
        super::set_secrets(Vec::new());
        assert_eq!(super::kind("open_not_found: C:\\Users\\me\\secret plans.docx"), "open_not_found (45 characters)");
        assert_eq!(super::kind("Could not do \"pay Bob 500\""), "(26 characters)");
        assert_eq!(super::kind("\"type hunter2\" refused"), "(22 characters)");
        assert_eq!(super::kind("hunter2 is not a command"), "(24 characters)");
        assert_eq!(super::kind("timeout"), "timeout (7 characters)");
    }

    #[test]
    fn stamp_looks_like_iso() {
        let s = super::stamp();
        assert_eq!(s.len(), 24, "{s}");
        assert!(s.starts_with("20") && s.ends_with('Z'), "{s}");
    }
}
