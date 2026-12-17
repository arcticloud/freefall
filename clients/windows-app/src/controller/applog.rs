//! `%LOCALAPPDATA%\Freefall\logs\app.log`: what the app did, one line each,
//! rotated to `app.1.log` past 5 MB. Callers never pass keys, screen text,
//! spoken text or typed requests (only their kind and size).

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

pub fn default_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Freefall")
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
    let text = format!("{} {}\r\n", stamp(), line.replace(['\r', '\n'], " "));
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
    #[test]
    fn stamp_looks_like_iso() {
        let s = super::stamp();
        assert_eq!(s.len(), 24, "{s}");
        assert!(s.starts_with("20") && s.ends_with('Z'), "{s}");
    }
}
