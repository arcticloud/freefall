//! Password fields out of frames, the Windows reads (rules in
//! [`crate::secure`]): the focused element through UI Automation with short
//! timeouts on the capture thread, and a background scan of every window a
//! frame shows for IsPassword elements. Only bounds are read, never a value.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use freefall_client_core::privacy::TargetBinding;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_UNKNOWN};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement, TreeScope_Descendants,
    UIA_BoundingRectanglePropertyId, UIA_IsPasswordPropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow};
use windows::core::{IUnknown, Interface};

use super::probe;
use crate::secure::{self, Candidate, Focus, PasswordProp, SCAN_BUDGET_MS, SCAN_EVERY_MS, ScanResult, ScanWindow};
use crate::winlist;

/// At most this many fields from one scan; more fails the scan (and holds).
const MAX_FIELDS: usize = 200;
/// UI Automation timeouts: a hung app holds the frame, never the session.
const TIMEOUT_MS: u32 = 300;

fn client() -> Option<IUIAutomation> {
    // SAFETY: COM is initialized on the calling thread; plain setters.
    unsafe {
        let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        uia.SetConnectionTimeout(TIMEOUT_MS).ok()?;
        uia.SetTransactionTimeout(TIMEOUT_MS).ok()?;
        uia.cast().ok()
    }
}

/// The last scan asked for and the last one done.
#[derive(Default)]
struct Scans {
    asked: Option<(Instant, Vec<ScanWindow>)>,
    done: Option<Done>,
}

struct Done {
    started: Instant,
    windows: Vec<ScanWindow>,
    fields: Vec<[f64; 4]>,
    ok: bool,
}

pub struct SecureMask {
    uia: Option<IUIAutomation>,
    /// UIA's "not supported" marker, what ignoreDefault reads answer with.
    not_supported: Option<IUnknown>,
    /// The scans, and a signal for every one that is done.
    last: Arc<(Mutex<Scans>, Condvar)>,
    scans: Option<Sender<Vec<ScanWindow>>>,
}

impl Scans {
    fn result(&self, now: Instant) -> Option<ScanResult> {
        self.done.as_ref().map(|d| ScanResult {
            windows: d.windows.clone(),
            fields: d.fields.clone(),
            ok: d.ok,
            age_ms: now.saturating_duration_since(d.started).as_millis() as u64,
        })
    }
}

impl Default for SecureMask {
    fn default() -> Self {
        Self::new()
    }
}

/// The windows a frame shows, to be scanned (S9b): in Private mode the bound
/// app's windows; on the whole screen every visible window that meets
/// `region` ([`secure::screen_windows`]), Freefall's own and its overlays
/// left out (they are kept out of capture). Err holds the frame: too many
/// windows to scan in bounded time.
pub fn frame_windows(target: Option<TargetBinding>, region: [f64; 4]) -> Result<Vec<ScanWindow>, String> {
    if let Some(t) = target {
        return Ok(probe::windows()
            .into_iter()
            .filter(|(_, w)| w.owner == t)
            .map(|(hwnd, w)| ScanWindow { hwnd, rect: w.rect })
            .collect());
    }
    let own = std::process::id();
    let candidates: Vec<Candidate> = probe::raw_windows()
        .into_iter()
        .filter(|w| w.on_screen() && !winlist::is_overlay(&w.class, w.pid) && w.pid != own)
        .map(|w| Candidate {
            hwnd: w.hwnd,
            rect: w.rect(),
            covers: !w.click_through,
        })
        .collect();
    secure::screen_windows(&candidates, region).ok_or_else(|| {
        format!(
            "{} (more than {} windows)",
            secure::HOLD_SCAN_FAILED,
            secure::MAX_SCAN_WINDOWS
        )
    })
}

/// IsPassword with ignoreDefault: a provider that does not implement it
/// answers UIA's "not supported" marker instead of a default false.
fn password_prop(e: &IUIAutomationElement, not_supported: Option<&IUnknown>) -> PasswordProp {
    // SAFETY: a property read on this thread's client.
    let Ok(v) = (unsafe { e.GetCurrentPropertyValueEx(UIA_IsPasswordPropertyId, true) }) else {
        return PasswordProp::Unreadable;
    };
    classify(&v, not_supported)
}

fn classify(v: &VARIANT, not_supported: Option<&IUnknown>) -> PasswordProp {
    if v.vt() == VT_BOOL {
        return match bool::try_from(v) {
            Ok(true) => PasswordProp::Yes,
            Ok(false) => PasswordProp::No,
            Err(_) => PasswordProp::Unreadable,
        };
    }
    if v.vt() == VT_UNKNOWN
        && let (Ok(u), Some(ns)) = (IUnknown::try_from(v), not_supported)
        && u == *ns
    {
        return PasswordProp::NotSupported;
    }
    PasswordProp::Unreadable
}

impl SecureMask {
    /// On the capture thread (COM initialized by `win::init`). Without UI
    /// Automation every frame is held ([`secure::HOLD_NO_UIA`]).
    pub fn new() -> SecureMask {
        let last = Arc::new((Mutex::new(Scans::default()), Condvar::new()));
        let (tx, rx) = channel::<Vec<ScanWindow>>();
        let shared = last.clone();
        let scans = std::thread::Builder::new()
            .name("freefall-password-scan".into())
            .spawn(move || scan_loop(rx, shared))
            .ok()
            .map(|_| tx);
        let uia = client();
        // SAFETY: a plain getter on the client just made.
        let not_supported = uia.as_ref().and_then(|u| unsafe { u.ReservedNotSupportedValue() }.ok());
        SecureMask {
            uia,
            not_supported,
            last,
            scans,
        }
    }

    /// What has keyboard focus. In Private mode only a focus in the bound
    /// app's window counts (nothing else is in its frames), decided by the
    /// element's process and by the owner of the foreground window
    /// ([`secure::focus_counts`]): WebView2 content in the target runs in
    /// another process.
    pub fn focus(&self, target: Option<TargetBinding>) -> Focus {
        let Some(uia) = &self.uia else {
            return Focus::Unknown;
        };
        // SAFETY: UIA client calls on this thread; reads of bounds and flags only.
        unsafe {
            let Ok(e) = uia.GetFocusedElement() else {
                return Focus::Unknown;
            };
            if let Some(t) = target {
                let is_target = |pid: u32| pid == t.pid && probe::start_time(pid) == Some(t.start_time);
                let element = e.CurrentProcessId().ok().map(|p| is_target(p as u32));
                let front = GetForegroundWindow();
                let foreground = (!front.0.is_null())
                    .then(|| probe::owner_of(front).0)
                    .filter(|pid| *pid != 0)
                    .map(is_target);
                if !secure::focus_counts(element, foreground) {
                    return Focus::Plain;
                }
            }
            let prop = password_prop(&e, self.not_supported.as_ref());
            let control_type = e.CurrentControlType().ok().map(|c| c.0);
            let bounds = e.CurrentBoundingRectangle().ok().map(|r| {
                [
                    r.left as f64,
                    r.top as f64,
                    (r.right - r.left) as f64,
                    (r.bottom - r.top) as f64,
                ]
            });
            secure::focus_of(secure::is_password(prop, control_type), bounds)
        }
    }

    /// Before a frame of `shown` is taken: when no fresh scan covers these
    /// windows (the first frame after a pause, a window that opened or
    /// moved), ask for one and wait for it, at most [`secure::SCAN_WAIT_MS`]
    /// (N1). [`Self::verdict`] then judges the frame as before.
    pub fn settle(&self, shown: &[ScanWindow]) {
        let Some(tx) = self.scans.as_ref().filter(|_| self.uia.is_some() && !shown.is_empty()) else {
            return;
        };
        let pending = |s: &Scans| {
            secure::scan_verdict(shown, s.result(Instant::now()).as_ref()) == Err(secure::HOLD_SCAN_PENDING)
        };
        let (lock, done) = &*self.last;
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !pending(&s) {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(secure::SCAN_WAIT_MS);
        s.asked = Some((Instant::now(), shown.to_vec()));
        let _ = tx.send(shown.to_vec());
        while pending(&s) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            s = done.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// The rects to black out of a frame showing `shown` ([`frame_windows`]),
    /// taken between the `before` and `after` focus reads, or why it is held.
    /// Asks for a new scan when the windows changed or the last ask is due.
    pub fn verdict(&self, shown: Vec<ScanWindow>, before: Focus, after: Focus) -> Result<Vec<[f64; 4]>, String> {
        if self.uia.is_none() {
            return Err(secure::HOLD_NO_UIA.into());
        }
        let now = Instant::now();
        let mut s = self.last.0.lock().unwrap_or_else(|e| e.into_inner());
        let due = s.asked.as_ref().is_none_or(|(at, asked)| {
            *asked != shown || now.duration_since(*at) >= Duration::from_millis(SCAN_EVERY_MS)
        });
        if due
            && !shown.is_empty()
            && let Some(tx) = &self.scans
        {
            s.asked = Some((now, shown.clone()));
            let _ = tx.send(shown.clone());
        }
        let last = s.result(now);
        drop(s);
        secure::verdict(&[before, after], secure::scan_verdict(&shown, last.as_ref())).map_err(str::to_string)
    }
}

fn scan_loop(rx: Receiver<Vec<ScanWindow>>, last: Arc<(Mutex<Scans>, Condvar)>) {
    // SAFETY: this thread's own COM apartment, for its lifetime.
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    let Some(uia) = client() else {
        return;
    };
    while let Ok(mut windows) = rx.recv() {
        // Only the newest request counts.
        while let Ok(w) = rx.try_recv() {
            windows = w;
        }
        let started = Instant::now();
        let (fields, ok) = scan(&uia, &windows, started);
        let mut l = last.0.lock().unwrap_or_else(|e| e.into_inner());
        l.done = Some(Done {
            started,
            windows,
            fields,
            ok,
        });
        drop(l);
        last.1.notify_all();
    }
}

/// Every IsPassword element in `windows`: bounds only. Not ok (the frame is
/// held) when a window that still exists could not be read, a field's bounds
/// could not be read, there were more than [`MAX_FIELDS`], or the scan took
/// longer than [`SCAN_BUDGET_MS`]. A window that closed meanwhile is fine.
fn scan(uia: &IUIAutomation, windows: &[ScanWindow], started: Instant) -> (Vec<[f64; 4]>, bool) {
    let mut out = Vec::new();
    let budget = Duration::from_millis(SCAN_BUDGET_MS);
    // SAFETY: UIA client calls on this thread's client; bounds only.
    unsafe {
        let Ok(cond) = uia.CreatePropertyCondition(UIA_IsPasswordPropertyId, &VARIANT::from(true)) else {
            return (out, false);
        };
        let Ok(cache) = uia.CreateCacheRequest() else {
            return (out, false);
        };
        if cache.AddProperty(UIA_BoundingRectanglePropertyId).is_err() {
            return (out, false);
        }
        for w in windows {
            if started.elapsed() >= budget {
                return (out, false);
            }
            let h = probe::hwnd(w.hwnd);
            let found = uia
                .ElementFromHandle(h)
                .and_then(|root| root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache));
            let found = match found {
                Ok(f) => f,
                Err(_) if !IsWindow(Some(h)).as_bool() => continue,
                Err(_) => return (out, false),
            };
            let n = found.Length().unwrap_or(0);
            for i in 0..n {
                let rect = found.GetElement(i).and_then(|e| e.CachedBoundingRectangle());
                let Ok(r) = rect else {
                    return (out, false);
                };
                if out.len() >= MAX_FIELDS {
                    return (out, false);
                }
                out.push([
                    r.left as f64,
                    r.top as f64,
                    (r.right - r.left) as f64,
                    (r.bottom - r.top) as f64,
                ]);
            }
        }
    }
    let ok = started.elapsed() < budget;
    (out, ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UIA's "not supported" marker is told apart from a real false, and
    /// anything else is unreadable.
    #[test]
    fn ignore_default_answers_are_classified() {
        // SAFETY: this test thread's own apartment.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let uia = client().expect("UI Automation");
        // SAFETY: a plain getter.
        let ns = unsafe { uia.ReservedNotSupportedValue() }.unwrap();
        assert_eq!(classify(&VARIANT::from(true), Some(&ns)), PasswordProp::Yes);
        assert_eq!(classify(&VARIANT::from(false), Some(&ns)), PasswordProp::No);
        assert_eq!(
            classify(&VARIANT::from(ns.clone()), Some(&ns)),
            PasswordProp::NotSupported
        );
        assert_eq!(classify(&VARIANT::from(ns.clone()), None), PasswordProp::Unreadable);
        assert_eq!(classify(&VARIANT::default(), Some(&ns)), PasswordProp::Unreadable);
        assert_eq!(classify(&VARIANT::from(1i32), Some(&ns)), PasswordProp::Unreadable);
    }

    /// N1: the first frame after a pause waits (bounded) for the scan of
    /// the windows it shows instead of being held at once. Read only: the
    /// IsPassword flags and bounds of this desktop's windows.
    #[test]
    fn the_first_frame_after_a_pause_waits_for_its_scan() {
        // SAFETY: this test thread's own apartment.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mask = SecureMask::new();
        let region = [-100_000.0, -100_000.0, 200_000.0, 200_000.0];
        let Ok(shown) = frame_windows(None, region) else {
            eprintln!("more windows than one scan covers: skipped");
            return;
        };
        let started = Instant::now();
        mask.settle(&shown);
        let waited = started.elapsed();
        let v = mask.verdict(shown, Focus::Plain, Focus::Plain);
        eprintln!("waited {waited:?}: {v:?}");
        assert!(waited < Duration::from_millis(secure::SCAN_WAIT_MS + 200));
        assert_ne!(v, Err(secure::HOLD_SCAN_PENDING.to_string()));
    }

    /// The scan of this desktop's visible windows (read only: IsPassword and
    /// bounds) finishes inside its budget; prints how long it took.
    #[test]
    fn a_whole_screen_scan_stays_in_budget() {
        // SAFETY: this test thread's own apartment.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let uia = client().expect("UI Automation");
        let region = [-100_000.0, -100_000.0, 200_000.0, 200_000.0];
        let Ok(windows) = frame_windows(None, region) else {
            eprintln!("more windows than one scan covers: skipped");
            return;
        };
        let started = Instant::now();
        let (fields, ok) = scan(&uia, &windows, started);
        eprintln!(
            "scanned {} windows in {:?}: {} fields, ok {ok}",
            windows.len(),
            started.elapsed(),
            fields.len()
        );
        assert!(started.elapsed() < Duration::from_millis(SCAN_BUDGET_MS + 1000));
    }
}
