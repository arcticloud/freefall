//! Password fields out of frames, the Windows reads (rules in
//! [`crate::secure`]): the focused element through UI Automation with short
//! timeouts on the capture thread, and a background scan of one app's
//! windows for IsPassword elements. Only bounds are read, never a value.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use freefall_client_core::privacy::TargetBinding;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, TreeScope_Descendants, UIA_BoundingRectanglePropertyId,
    UIA_IsPasswordPropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::Interface;

use super::probe;
use crate::secure::{self, Focus, SCAN_EVERY_MS, SCAN_TTL_MS};

/// At most this many fields from one scan.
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

#[derive(Default)]
struct Scan {
    pid: u32,
    at: Option<Instant>,
    rects: Vec<[f64; 4]>,
    asked: Option<Instant>,
}

pub struct SecureMask {
    uia: Option<IUIAutomation>,
    last: Arc<Mutex<Scan>>,
    scans: Option<Sender<u32>>,
}

impl Default for SecureMask {
    fn default() -> Self {
        Self::new()
    }
}

impl SecureMask {
    /// On the capture thread (COM initialized by `win::init`). Without UI
    /// Automation every frame is held ([`secure::HOLD_NO_UIA`]).
    pub fn new() -> SecureMask {
        let last = Arc::new(Mutex::new(Scan::default()));
        let (tx, rx) = channel::<u32>();
        let shared = last.clone();
        let scans = std::thread::Builder::new()
            .name("freefall-password-scan".into())
            .spawn(move || scan_loop(rx, shared))
            .ok()
            .map(|_| tx);
        SecureMask {
            uia: client(),
            last,
            scans,
        }
    }

    /// What has keyboard focus: in Private mode only the bound app counts
    /// (nothing else is in its frames).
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
                let pid = e.CurrentProcessId().map(|p| p as u32).unwrap_or(0);
                if pid != t.pid || probe::start_time(pid) != Some(t.start_time) {
                    return Focus::Plain;
                }
            }
            let is_password = e.CurrentIsPassword().ok().map(|b| b.as_bool());
            let bounds = e.CurrentBoundingRectangle().ok().map(|r| {
                [
                    r.left as f64,
                    r.top as f64,
                    (r.right - r.left) as f64,
                    (r.bottom - r.top) as f64,
                ]
            });
            secure::focus_of(is_password, bounds)
        }
    }

    /// The rects to black out of a frame taken between the `before` and
    /// `after` focus reads, or why it is held. Asks for a fresh scan of the
    /// app the frame shows (the bound app, else the app in front).
    pub fn verdict(&self, target: Option<TargetBinding>, before: Focus, after: Focus) -> Result<Vec<[f64; 4]>, String> {
        if self.uia.is_none() {
            return Err(secure::HOLD_NO_UIA.into());
        }
        let pid = match target {
            Some(t) => t.pid,
            // SAFETY: a plain read.
            None => probe::owner_of(unsafe { GetForegroundWindow() }).0,
        };
        let known = self.known(pid);
        secure::verdict(&[before, after], &known).map_err(str::to_string)
    }

    /// The last scan's fields of `pid` when fresh; asks for a new scan when
    /// the last one is due. Freefall's own windows are never scanned (they
    /// are kept out of capture, and their UI thread must not wait on this).
    fn known(&self, pid: u32) -> Vec<[f64; 4]> {
        if pid == 0 || pid == std::process::id() {
            return Vec::new();
        }
        let now = Instant::now();
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let due = last.pid != pid
            || last
                .asked
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(SCAN_EVERY_MS));
        if due && let Some(tx) = &self.scans {
            last.asked = Some(now);
            if last.pid != pid {
                last.pid = pid;
                last.at = None;
                last.rects.clear();
            }
            let _ = tx.send(pid);
        }
        let fresh = last
            .at
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(SCAN_TTL_MS));
        if fresh { last.rects.clone() } else { Vec::new() }
    }
}

fn scan_loop(rx: Receiver<u32>, last: Arc<Mutex<Scan>>) {
    // SAFETY: this thread's own COM apartment, for its lifetime.
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    let Some(uia) = client() else {
        return;
    };
    while let Ok(mut pid) = rx.recv() {
        // Only the newest request counts.
        while let Ok(p) = rx.try_recv() {
            pid = p;
        }
        let rects = scan(&uia, pid);
        let mut l = last.lock().unwrap_or_else(|e| e.into_inner());
        if l.pid == pid {
            l.rects = rects;
            l.at = Some(Instant::now());
        }
    }
}

/// Every IsPassword element in `pid`'s visible top-level windows: bounds only.
fn scan(uia: &IUIAutomation, pid: u32) -> Vec<[f64; 4]> {
    let mut out = Vec::new();
    // SAFETY: UIA client calls on this thread's client; bounds only.
    unsafe {
        let Ok(cond) = uia.CreatePropertyCondition(UIA_IsPasswordPropertyId, &VARIANT::from(true)) else {
            return out;
        };
        let Ok(cache) = uia.CreateCacheRequest() else {
            return out;
        };
        if cache.AddProperty(UIA_BoundingRectanglePropertyId).is_err() {
            return out;
        }
        for (hwnd, w) in probe::windows() {
            if w.owner.pid != pid || out.len() >= MAX_FIELDS {
                continue;
            }
            let Ok(root) = uia.ElementFromHandle(probe::hwnd(hwnd)) else {
                continue;
            };
            let Ok(found) = root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache) else {
                continue;
            };
            let n = found.Length().unwrap_or(0);
            for i in 0..n {
                if out.len() >= MAX_FIELDS {
                    break;
                }
                if let Ok(e) = found.GetElement(i)
                    && let Ok(r) = e.CachedBoundingRectangle()
                {
                    out.push([
                        r.left as f64,
                        r.top as f64,
                        (r.right - r.left) as f64,
                        (r.bottom - r.top) as f64,
                    ]);
                }
            }
        }
    }
    out
}
