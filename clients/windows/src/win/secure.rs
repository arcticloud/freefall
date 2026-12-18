//! Password fields out of frames, the Windows reads (rules in
//! [`crate::secure`]): the focused element through UI Automation with short
//! timeouts on the capture thread, and a background scan of every window a
//! frame shows for IsPassword elements, kept per window. Only bounds are
//! read, never a value.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use freefall_client_core::privacy::TargetBinding;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_UNKNOWN};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition,
    IUIAutomationElement, TreeScope_Descendants, UIA_BoundingRectanglePropertyId, UIA_IsPasswordPropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow};
use windows::core::{IUnknown, Interface};

use super::probe;
use crate::secure::{self, Candidate, Focus, PasswordProp, SCAN_BUDGET_MS, SCAN_EVERY_MS, ScanWindow, Scanned, Seen};
use crate::winlist;

/// At most this many fields in one window; more fails its scan (it is blacked out).
const MAX_FIELDS: usize = 200;
/// UI Automation timeouts: a hung app costs its own rectangle, never the
/// session. The foreground window gets longer (N5).
const TIMEOUT_MS: u32 = 300;
const FRONT_TIMEOUT_MS: u32 = 800;

/// UI Automation clients made at the same moment on two threads of one
/// process can fail (E_FAIL from their first calls): made one at a time.
static MAKING: Mutex<()> = Mutex::new(());

fn client2() -> Option<IUIAutomation2> {
    let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: COM is initialized on the calling thread; plain setters.
    unsafe {
        let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        uia.SetConnectionTimeout(TIMEOUT_MS).ok()?;
        uia.SetTransactionTimeout(TIMEOUT_MS).ok()?;
        Some(uia)
    }
}

fn client() -> Option<IUIAutomation> {
    client2()?.cast().ok()
}

/// The scan of one window: where it was, when its scan started, the fields
/// (None: the scan of it failed).
struct Entry {
    pid: u32,
    rect: [f64; 4],
    at: Instant,
    fields: Option<Vec<[f64; 4]>>,
}

/// The scan results per window, and when a scan was last asked for.
#[derive(Default)]
struct Cache {
    entries: HashMap<isize, Entry>,
    asked: Option<Instant>,
}

impl Cache {
    fn look(&self, now: Instant) -> impl Fn(isize) -> Option<Scanned> + '_ {
        move |h| {
            self.entries.get(&h).map(|e| Scanned {
                pid: e.pid,
                rect: e.rect,
                age_ms: now.saturating_duration_since(e.at).as_millis() as u64,
                fields: e.fields.clone(),
            })
        }
    }

    fn seen(&self, shown: &[ScanWindow], front: Option<isize>, now: Instant) -> Vec<Seen> {
        let look = self.look(now);
        shown
            .iter()
            .enumerate()
            .map(|(i, w)| secure::seen(i, w, front == Some(w.hwnd), look(w.hwnd).as_ref()))
            .collect()
    }
}

/// One request to the scan thread: the windows of a frame, topmost first,
/// and the foreground window.
struct Ask {
    windows: Vec<ScanWindow>,
    front: Option<isize>,
}

pub struct SecureMask {
    uia: Option<IUIAutomation>,
    /// UIA's "not supported" marker, what ignoreDefault reads answer with.
    not_supported: Option<IUnknown>,
    /// The scans, and a signal for every window scanned.
    cache: Arc<(Mutex<Cache>, Condvar)>,
    scans: Option<Sender<Ask>>,
    /// The windows blacked out whole in the last frame, and a note for the
    /// log when that changed.
    blacked: Mutex<(Vec<isize>, Option<String>)>,
}

impl Default for SecureMask {
    fn default() -> Self {
        Self::new()
    }
}

fn foreground() -> Option<isize> {
    // SAFETY: a plain read.
    let h = unsafe { GetForegroundWindow() };
    (!h.0.is_null()).then_some(h.0 as isize)
}

/// The windows a frame shows, to be scanned (S9b): in Private mode the bound
/// app's windows; on the whole screen every visible window that meets
/// `region` ([`secure::screen_windows`]), this process's windows that are
/// kept out of capture and its overlays left out. Err holds the frame: the
/// window list could not be read.
pub fn frame_windows(target: Option<TargetBinding>, region: [f64; 4]) -> Result<Vec<ScanWindow>, String> {
    let raw = probe::try_raw_windows().ok_or(secure::HOLD_SCAN_FAILED)?;
    if let Some(t) = target {
        return Ok(winlist::window_infos(&raw, &probe::start_time)
            .into_iter()
            .filter(|(_, w)| w.owner == t)
            .map(|(hwnd, w)| ScanWindow {
                hwnd,
                pid: w.owner.pid,
                rect: w.rect,
                visible: vec![w.rect],
            })
            .collect());
    }
    let own = std::process::id();
    let candidates: Vec<Candidate> = raw.iter().filter_map(|w| candidate(w, own)).collect();
    Ok(secure::screen_windows(&candidates, region))
}

/// A window of a whole-screen frame, for the scan: every visible window but
/// this process's overlays (they hold no field) and its windows that Windows
/// keeps out of capture (they are in no frame, so opening or closing them
/// cannot hold a frame). This process's other windows (the panel, Settings)
/// are scanned, since "let the model see Heffy" puts them in frames, but
/// never cover anything: kept out of capture otherwise, what lies under them
/// is in the frame (AUDIT-R1 N9).
///
/// Trusting `excluded_from_capture` here is only safe when the pixels are
/// fresh: `WinCapture` checks the frame's compositor timestamp after every
/// affinity or visibility change, and `Guarded` holds a frame that cannot be
/// proven composed after that change (S8/S11c). A stale frame that still
/// shows an excluded Heffy window is then never sent (HELD).
fn candidate(w: &winlist::RawWindow, own: u32) -> Option<Candidate> {
    let ours = w.pid == own;
    (w.on_screen() && !winlist::is_overlay(&w.class, w.pid) && !(ours && w.excluded_from_capture)).then(|| Candidate {
        hwnd: w.hwnd,
        pid: w.pid,
        rect: w.rect(),
        covers: w.covers() && !ours,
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
        let cache = Arc::new((Mutex::new(Cache::default()), Condvar::new()));
        let (tx, rx) = channel::<Ask>();
        let shared = cache.clone();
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
            cache,
            scans,
            blacked: Mutex::new((Vec::new(), None)),
        }
    }

    /// What has keyboard focus. In Private mode only a focus in the bound
    /// app's window counts (nothing else is in its frames), decided by the
    /// element's process and by the owner of the foreground window
    /// ([`secure::focus_counts`]): WebView2 content in the target runs in
    /// another process.
    pub fn focus(&self, target: Option<TargetBinding>) -> Focus {
        let Some(uia) = &self.uia else {
            return Focus::Unknown(None);
        };
        // SAFETY: UIA client calls on this thread; reads of bounds and flags only.
        unsafe {
            let Ok(e) = uia.GetFocusedElement() else {
                return Focus::Unknown(None);
            };
            let front = GetForegroundWindow();
            if let Some(t) = target {
                let is_target = |pid: u32| match pid {
                    0 => None,
                    p if p != t.pid => Some(false),
                    p => probe::start_time(p).map(|time| time == t.start_time),
                };
                let element = e.CurrentProcessId().ok().and_then(|p| is_target(p as u32));
                let foreground = (!front.0.is_null())
                    .then(|| probe::owner_of(front).0)
                    .and_then(is_target);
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
                    r.right as f64 - r.left as f64,
                    r.bottom as f64 - r.top as f64,
                ]
            });
            let mut is_password = secure::is_password(prop, control_type);
            // N4: a classic console's text is plain.
            if prop == PasswordProp::NotSupported
                && !front.0.is_null()
                && secure::plain_console(&probe::class_of(front.0 as isize), control_type)
            {
                is_password = Some(false);
            }
            secure::focus_of(is_password, bounds)
        }
    }

    /// Before a frame of `shown` is taken: ask for a scan of the windows in
    /// it that are not scanned where they are now, or are due, and wait for
    /// the ones a frame cannot use yet, at most [`secure::SCAN_WAIT_MS`]
    /// (N1). A window scanned in the meantime wakes the wait at once.
    pub fn settle(&self, shown: &[ScanWindow]) {
        let Some(tx) = self.scans.as_ref().filter(|_| self.uia.is_some() && !shown.is_empty()) else {
            return;
        };
        let front = foreground();
        let (lock, scanned) = &*self.cache;
        let mut c = lock.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let seen = c.seen(shown, front, now);
        let pending = |s: &[Seen]| s.contains(&Seen::Pending);
        let recently = c
            .asked
            .is_some_and(|at| now.duration_since(at) < Duration::from_millis(SCAN_EVERY_MS));
        if pending(&seen) || (seen.contains(&Seen::Due) && !recently) {
            c.asked = Some(now);
            let _ = tx.send(Ask {
                windows: shown.to_vec(),
                front,
            });
        }
        if !pending(&seen) {
            return;
        }
        let deadline = now + Duration::from_millis(secure::SCAN_WAIT_MS);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            c = scanned.wait_timeout(c, left).unwrap_or_else(|e| e.into_inner()).0;
            if !pending(&c.seen(shown, front, Instant::now())) {
                return;
            }
        }
    }

    /// The rects to black out of a frame showing `shown` ([`frame_windows`]),
    /// taken between the `before` and `after` focus reads, or why it is held:
    /// the password fields of every window scanned where it is now, and the
    /// visible parts of every window that is not (N5).
    pub fn verdict(&self, shown: &[ScanWindow], before: Focus, after: Focus) -> Result<Vec<[f64; 4]>, String> {
        if self.uia.is_none() {
            return Err(secure::HOLD_NO_UIA.into());
        }
        let front = foreground();
        let c = self.cache.0.lock().unwrap_or_else(|e| e.into_inner());
        let (rects, whole) = secure::scan_rects(shown, front, &c.look(Instant::now()));
        drop(c);
        let mut b = self.blacked.lock().unwrap_or_else(|e| e.into_inner());
        if b.0 != whole {
            let classes: Vec<String> = whole.iter().map(|h| probe::class_of(*h)).collect();
            b.1 = Some(if whole.is_empty() {
                "password scan: every window in the frame is checked again".into()
            } else {
                format!(
                    "password scan: blacked out, not checked in time or could not be checked: {}",
                    classes.join(", ")
                )
            });
            b.0 = whole;
        }
        drop(b);
        secure::verdict(&[before, after], rects).map_err(str::to_string)
    }

    /// A log line when the windows blacked out whole changed since the last
    /// time it was asked.
    pub fn take_note(&self) -> Option<String> {
        self.blacked.lock().unwrap_or_else(|e| e.into_inner()).1.take()
    }
}

fn scan_loop(rx: Receiver<Ask>, cache: Arc<(Mutex<Cache>, Condvar)>) {
    // SAFETY: this thread's own COM apartment, for its lifetime.
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    // Tried a few times: without this thread every window is blacked out.
    let mut made = None;
    for _ in 0..10 {
        if let Some(uia) = client2()
            && let Ok(query) = Query::new(&uia)
        {
            made = Some((uia, query));
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let Some((uia, query)) = made else {
        return;
    };
    let budget = Duration::from_millis(SCAN_BUDGET_MS);
    while let Ok(mut ask) = rx.recv() {
        // Only the newest request counts.
        while let Ok(a) = rx.try_recv() {
            ask = a;
        }
        let started = Instant::now();
        // The foreground window first, then the ones a frame cannot use,
        // then the ones that are due; topmost first within each.
        let mut todo: Vec<(u8, &ScanWindow)> = {
            let c = cache.0.lock().unwrap_or_else(|e| e.into_inner());
            c.seen(&ask.windows, ask.front, started)
                .into_iter()
                .zip(&ask.windows)
                .filter_map(|(s, w)| {
                    let front = ask.front == Some(w.hwnd);
                    match s {
                        Seen::Pending | Seen::Due | Seen::Failed if front => Some((0, w)),
                        Seen::Pending => Some((1, w)),
                        Seen::Due => Some((2, w)),
                        _ => None,
                    }
                })
                .collect()
        };
        todo.sort_by_key(|(rank, _)| *rank);
        for (_, w) in todo {
            if started.elapsed() >= budget {
                break;
            }
            let front = ask.front == Some(w.hwnd);
            // SAFETY: a plain setter on this thread's client.
            let _ = unsafe { uia.SetTransactionTimeout(if front { FRONT_TIMEOUT_MS } else { TIMEOUT_MS }) };
            let at = Instant::now();
            let fields = query.window(&uia, w.hwnd);
            let mut c = cache.0.lock().unwrap_or_else(|e| e.into_inner());
            match fields {
                Scan::Gone => {
                    c.entries.remove(&w.hwnd);
                }
                Scan::Fields(fields) => {
                    c.entries.insert(
                        w.hwnd,
                        Entry {
                            pid: w.pid,
                            rect: w.rect,
                            at,
                            fields,
                        },
                    );
                }
            }
            drop(c);
            cache.1.notify_all();
        }
        // Forget windows no frame shows any more.
        let mut c = cache.0.lock().unwrap_or_else(|e| e.into_inner());
        c.entries.retain(|h, _| ask.windows.iter().any(|w| w.hwnd == *h));
    }
}

/// What the scan of one window found.
enum Scan {
    /// The window closed meanwhile.
    Gone,
    /// Its password fields; None: they could not be read (an error, a
    /// timeout, a field without bounds, more than [`MAX_FIELDS`]).
    Fields(Option<Vec<[f64; 4]>>),
}

/// The condition and cache request one scan thread reuses.
struct Query {
    cond: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
}

impl Query {
    fn new(uia: &IUIAutomation) -> windows::core::Result<Query> {
        let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: UIA client calls on this thread's client.
        unsafe {
            let cond = uia.CreatePropertyCondition(UIA_IsPasswordPropertyId, &VARIANT::from(true))?;
            let cache = uia.CreateCacheRequest()?;
            cache.AddProperty(UIA_BoundingRectanglePropertyId)?;
            Ok(Query { cond, cache })
        }
    }

    /// Every IsPassword element in one window: bounds only.
    fn window(&self, uia: &IUIAutomation, raw: isize) -> Scan {
        let h = probe::hwnd(raw);
        // SAFETY: UIA client calls on this thread's client; bounds only.
        unsafe {
            let found = uia
                .ElementFromHandle(h)
                .and_then(|root| root.FindAllBuildCache(TreeScope_Descendants, &self.cond, &self.cache));
            let found = match found {
                Ok(f) => f,
                Err(_) if !IsWindow(Some(h)).as_bool() => return Scan::Gone,
                Err(_) => return Scan::Fields(None),
            };
            let Ok(n) = found.Length() else {
                return Scan::Fields(None);
            };
            if n as usize > MAX_FIELDS {
                return Scan::Fields(None);
            }
            let mut out = Vec::new();
            for i in 0..n {
                let Ok(r) = found.GetElement(i).and_then(|e| e.CachedBoundingRectangle()) else {
                    return Scan::Fields(None);
                };
                out.push([
                    r.left as f64,
                    r.top as f64,
                    r.right as f64 - r.left as f64,
                    r.bottom as f64 - r.top as f64,
                ]);
            }
            Scan::Fields(Some(out))
        }
    }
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

    /// N1, N5: the first frame after a pause waits (bounded) for the scan of
    /// the windows it shows instead of being held; the next frame of the same
    /// windows needs no wait (the scans are kept per window). Read only: the
    /// IsPassword flags and bounds of this desktop's windows.
    #[test]
    fn the_first_frame_after_a_pause_waits_for_its_scan() {
        // SAFETY: this test thread's own apartment.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mask = SecureMask::new();
        let region = [-100_000.0, -100_000.0, 200_000.0, 200_000.0];
        let shown = frame_windows(None, region).expect("the window list");
        let started = Instant::now();
        mask.settle(&shown);
        let waited = started.elapsed();
        let v = mask.verdict(&shown, Focus::Plain, Focus::Plain);
        let front = foreground();
        let c = mask.cache.0.lock().unwrap();
        let seen = c.seen(&shown, front, Instant::now());
        drop(c);
        eprintln!("waited {waited:?} for {} windows: {seen:?}", shown.len());
        assert!(waited < Duration::from_millis(secure::SCAN_WAIT_MS + 200));
        assert!(v.is_ok(), "a scan never holds the whole frame: {v:?}");
        if waited < Duration::from_millis(secure::SCAN_WAIT_MS) {
            assert!(!seen.contains(&Seen::Pending), "every window scanned");
        }
        let again = Instant::now();
        mask.settle(&shown);
        assert!(
            again.elapsed() < Duration::from_millis(100) || seen.contains(&Seen::Pending),
            "the same windows again: no new wait ({:?})",
            again.elapsed()
        );
    }

    /// AUDIT-R1 N9: Heffy's own panel is scanned (it is in frames when the
    /// user lets the model see Heffy) but never hides what is under it (it
    /// is kept out of capture otherwise); its overlays are left out.
    #[test]
    fn heffy_s_own_windows_are_scanned_and_cover_nothing() {
        let me = std::process::id();
        let w = |pid: u32, class: &str| winlist::RawWindow {
            hwnd: 1,
            pid,
            visible: true,
            exact: true,
            bounds: [0, 0, 800, 600],
            class: class.into(),
            ..Default::default()
        };
        assert_eq!(candidate(&w(me, "HeffyPanel"), me).map(|c| c.covers), Some(false));
        assert_eq!(candidate(&w(me + 1, "Notepad"), me).map(|c| c.covers), Some(true));
        assert_eq!(candidate(&w(me, winlist::OVERLAY_CLASS), me), None);
        let mut hidden = w(me + 1, "Notepad");
        hidden.visible = false;
        assert_eq!(candidate(&hidden, me), None);
        // Kept out of capture by WDA_EXCLUDEFROMCAPTURE: not in a frame, so
        // its closing (the confirmation panel) cannot fail the window check.
        let mut out = w(me, "HeffyPanel");
        out.excluded_from_capture = true;
        assert_eq!(candidate(&out, me), None);
        let mut seen = w(me, "HeffyPanel");
        seen.excluded_from_capture = false;
        assert_eq!(candidate(&seen, me).map(|c| c.hwnd), Some(1));
    }

    /// The scan of this desktop's visible windows (read only: IsPassword and
    /// bounds), window by window; prints how long each took.
    #[test]
    fn a_whole_screen_scan_stays_in_budget() {
        // SAFETY: this test thread's own apartment.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let uia = client2().expect("UI Automation");
        let query = Query::new(&uia).expect("a query");
        let region = [-100_000.0, -100_000.0, 200_000.0, 200_000.0];
        let windows = frame_windows(None, region).expect("the window list");
        let started = Instant::now();
        for w in &windows {
            let at = Instant::now();
            let found = match query.window(&uia, w.hwnd) {
                Scan::Gone => "gone".to_string(),
                Scan::Fields(None) => "failed".to_string(),
                Scan::Fields(Some(f)) => format!("{} fields", f.len()),
            };
            eprintln!("{:>8?} {:?}: {found}", at.elapsed(), probe::class_of(w.hwnd));
        }
        eprintln!("scanned {} windows in {:?}", windows.len(), started.elapsed());
        assert!(started.elapsed() < Duration::from_millis(SCAN_BUDGET_MS + 1000));
    }
}
