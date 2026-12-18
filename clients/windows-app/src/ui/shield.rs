//! Heffy's own windows are visible to ordinary screenshots (Win+Shift+S, OBS,
//! Snipping Tool) almost all the time: they only go out of screen capture
//! (`WDA_EXCLUDEFROMCAPTURE`) while the agent is grabbing a frame for the
//! model, unless the user lets the model see Heffy. When Windows refuses to
//! hide a window on screen for that grab, the window would show in the frame,
//! and a page could then lead the agent to its Settings or its Yes. So frames
//! are held: the capture refuses to grab while such a window shows, and the
//! session's frame-hold report (S8) tells the user why and ends the task if it
//! lasts (S11c).

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use freefall_client_core::backend::{Capture, Frame};
use freefall_client_core::privacy::{CapturePlan, TargetBinding, WindowInfo};
use freefall_client_core::protocol::DisplayInfo;

/// Why frames are held, as the panel and `client.state` say it.
pub const HELD: &str = "Heffy could not hide its own window from screen capture, so no frames go to the model.";
const MENU: &str = "Heffy's tray menu is open. Close it to resume screen capture.";

/// Windows creates the tray popup itself. Its lifetime can fit entirely
/// inside one grab, so compare generations as well as checking visibility.
#[derive(Debug, Default)]
struct Menus {
    open: usize,
    generation: u64,
}

impl Menus {
    fn begin(&mut self) {
        self.open += 1;
        self.generation = self.generation.wrapping_add(1);
    }

    fn snapshot(&self) -> Result<u64, String> {
        if self.open != 0 { Err(MENU.into()) } else { Ok(self.generation) }
    }
}

pub struct TrayMenu(());

pub fn tray_menu() -> TrayMenu {
    lock().menus.begin();
    TrayMenu(())
}

impl Drop for TrayMenu {
    fn drop(&mut self) {
        lock().menus.open -= 1;
    }
}

/// The windows Windows would not hide from capture.
#[derive(Debug, Default)]
pub struct Shield {
    open: HashSet<isize>,
    menus: Menus,
    /// Heffy's windows: true when the person lets the model see Heffy
    /// (`see_freefall`), so it need not be hidden during a grab.
    windows: HashMap<isize, bool>,
    /// Windows currently out of capture, as Windows applied it.
    hidden: HashSet<isize>,
    /// Grabs in progress (normally 0 or 1).
    grabbing: usize,
}

impl Shield {
    /// What setting a window's affinity did: `hide` asked to keep it out
    /// of capture, `ok` says Windows did.
    pub fn report(&mut self, hwnd: isize, hide: bool, ok: bool) {
        if hide && !ok {
            self.open.insert(hwnd);
        } else {
            self.open.remove(&hwnd);
        }
    }

    /// Tracks one of Heffy's windows and answers whether it must be hidden
    /// from capture right now (only during a grab, and only when the model
    /// may not see Heffy).
    pub fn track(&mut self, hwnd: isize, visible_to_model: bool) -> bool {
        self.windows.insert(hwnd, visible_to_model);
        self.should_hide(visible_to_model)
    }

    /// Forgets a window Heffy destroyed, so a reused handle is never taken
    /// for one of ours.
    pub fn forget(&mut self, hwnd: isize) {
        self.windows.remove(&hwnd);
        self.hidden.remove(&hwnd);
        self.open.remove(&hwnd);
    }

    fn should_hide(&self, visible_to_model: bool) -> bool {
        self.grabbing > 0 && !visible_to_model
    }

    /// Starts a grab: the windows the model may not see must be hidden.
    fn start_grab(&mut self) -> Vec<isize> {
        self.grabbing += 1;
        if self.grabbing == 1 {
            self.windows
                .iter()
                .filter(|(_, allowed)| !**allowed)
                .map(|(&h, _)| h)
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Ends a grab: every tracked window is visible to capture again for
    /// ordinary screenshots.
    fn end_grab(&mut self) -> Vec<isize> {
        self.grabbing = self.grabbing.saturating_sub(1);
        if self.grabbing == 0 {
            self.open.clear();
            self.windows.keys().copied().collect()
        } else {
            Vec::new()
        }
    }

    /// Why frames must be held now: a window that should be out of capture
    /// is not and shows. `shows(hwnd)` is None for a window that is gone.
    pub fn held(&mut self, shows: impl Fn(isize) -> Option<bool>) -> Option<&'static str> {
        let mut held = false;
        self.open.retain(|h| match shows(*h) {
            None => false,
            Some(visible) => {
                held |= visible;
                true
            }
        });
        held.then_some(HELD)
    }
}

fn global() -> &'static Mutex<Shield> {
    static S: OnceLock<Mutex<Shield>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shield::default()))
}

fn lock() -> std::sync::MutexGuard<'static, Shield> {
    global().lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(windows)]
fn apply(hwnd: isize, hide: bool, s: &mut Shield) -> Result<(), String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE};
    let aff = if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    // SAFETY: a plain call on a window of this process (a gone window just
    // makes the call fail).
    let r = unsafe { SetWindowDisplayAffinity(HWND(hwnd as *mut _), aff) };
    let ok = r.is_ok();
    s.report(hwnd, hide, ok);
    if ok {
        if hide {
            s.hidden.insert(hwnd);
        } else {
            s.hidden.remove(&hwnd);
        }
    }
    r.map_err(|e| format!("SetWindowDisplayAffinity: {e}"))
}

#[cfg(not(windows))]
fn apply(hwnd: isize, hide: bool, s: &mut Shield) -> Result<(), String> {
    s.report(hwnd, hide, true);
    if hide {
        s.hidden.insert(hwnd);
    } else {
        s.hidden.remove(&hwnd);
    }
    Ok(())
}

#[cfg(windows)]
fn visible(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible};
    let h = HWND(hwnd as *mut _);
    // SAFETY: plain reads; a stale handle reads as gone.
    unsafe { IsWindow(Some(h)).as_bool() && IsWindowVisible(h).as_bool() }
}

#[cfg(not(windows))]
fn visible(_: isize) -> bool {
    false
}

/// Tracks `hwnd` as one of Heffy's windows. `visible` is `see_freefall`:
/// true means the model may see Heffy even in frames. Outside a grab every
/// window is visible to capture; during a grab the others are hidden.
#[cfg(windows)]
pub fn set_affinity(hwnd: windows::Win32::Foundation::HWND, visible: bool) -> Result<(), String> {
    let key = hwnd.0 as isize;
    let mut s = lock();
    let hide = s.track(key, visible);
    apply(key, hide, &mut s)
}

/// Forgets a window Heffy destroyed.
pub fn forget(hwnd: isize) {
    lock().forget(hwnd);
}

/// Restores every Heffy window to ordinary visibility when it drops.
pub struct Grab(());

/// Starts hiding Heffy's own windows from screen capture for one grab. The
/// bool says whether a window on screen actually changed, so the capture
/// backend takes a frame composed after the change. Dropping the guard makes
/// the windows visible to capture again.
pub fn begin_grab() -> (Grab, bool) {
    let mut s = lock();
    let hide = s.start_grab();
    let mut changed = false;
    for h in hide {
        let was_visible = visible(h);
        let already_hidden = s.hidden.contains(&h);
        if let Err(e) = apply(h, true, &mut s) {
            eprintln!("heffy: {e}");
        }
        if was_visible && !already_hidden {
            changed = true;
        }
    }
    (Grab(()), changed)
}

impl Drop for Grab {
    fn drop(&mut self) {
        let mut s = lock();
        let show = s.end_grab();
        for h in show {
            if let Err(e) = apply(h, false, &mut s) {
                eprintln!("heffy: {e}");
            }
        }
    }
}

/// Why frames are held now, if they are.
#[cfg(windows)]
pub fn held_now() -> Option<&'static str> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible};
    lock().held(|h| {
        let hwnd = HWND(h as *mut _);
        // SAFETY: plain reads; a stale handle reads as gone.
        unsafe { IsWindow(Some(hwnd)).as_bool().then(|| IsWindowVisible(hwnd).as_bool()) }
    })
}

#[cfg(not(windows))]
pub fn held_now() -> Option<&'static str> {
    None
}

/// Check both sides of the grab without holding a lock over the backend.
pub struct Guarded {
    inner: Box<dyn Capture>,
    held: Box<dyn FnMut() -> Option<&'static str>>,
}

impl Guarded {
    pub fn new(inner: Box<dyn Capture>, held: Box<dyn FnMut() -> Option<&'static str>>) -> Guarded {
        Guarded { inner, held }
    }
}

impl Capture for Guarded {
    fn refresh(&mut self) {
        self.inner.refresh()
    }
    fn displays(&self) -> Vec<DisplayInfo> {
        self.inner.displays()
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.inner.display_bounds(display)
    }
    fn active_display(&self) -> Option<u32> {
        self.inner.active_display()
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.inner.windows()
    }
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let before = lock().menus.snapshot()?;
        // Keep any frame queued before the change, then hide Heffy's windows
        // for this grab only. If a window on screen changed, let the backend
        // take a frame composed after it.
        self.inner.before_affinity_change();
        let (_grab, changed) = begin_grab();
        if changed {
            self.inner.after_affinity_change();
        }
        if let Some(why) = (self.held)() {
            return Err(why.into());
        }
        let frame = self.inner.grab(display, plan)?;
        if let Some(why) = (self.held)() {
            return Err(why.into());
        }
        if lock().menus.snapshot()? != before {
            return Err("Heffy's tray menu was visible during screen capture.".into());
        }
        Ok(frame)
    }
    fn take_note(&mut self) -> Option<String> {
        self.inner.take_note()
    }
    fn pointer(&self) -> Option<[f64; 2]> {
        self.inner.pointer()
    }
    fn frontmost(&self) -> Option<TargetBinding> {
        self.inner.frontmost()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn a_refused_window_holds_frames_while_it_shows() {
        let mut s = Shield::default();
        s.report(7, true, true);
        assert_eq!(s.held(|_| Some(true)), None, "hidden from capture as asked");
        s.report(7, true, false);
        assert_eq!(s.held(|_| Some(true)), Some(HELD));
        assert_eq!(s.held(|_| Some(false)), None, "not on screen: nothing to see");
        assert_eq!(s.held(|_| Some(true)), Some(HELD), "shown again: held again");
        // The user lets the model see Heffy: nothing to hide.
        s.report(7, false, true);
        assert_eq!(s.held(|_| Some(true)), None);
        // A refused window that is gone no longer counts.
        s.report(8, true, false);
        assert_eq!(s.held(|_| None), None);
        assert_eq!(s.held(|_| Some(true)), None);
        // A later success clears the refusal.
        s.report(9, true, false);
        s.report(9, true, true);
        assert_eq!(s.held(|_| Some(true)), None);
    }

    #[test]
    fn a_menu_that_opens_and_closes_during_capture_discards_only_that_frame() {
        let mut menus = Menus::default();
        let before = menus.snapshot().unwrap();
        menus.begin();
        assert!(menus.snapshot().is_err());
        menus.open -= 1;
        let after = menus.snapshot().unwrap();
        assert_ne!(before, after);
        assert_eq!(menus.snapshot().unwrap(), after);
    }

    #[test]
    fn a_frame_must_still_be_safe_when_the_grab_finishes() {
        let (b, _) = freefall_client_core::fakes::backends(None);
        let mut checks = [None, Some(HELD), None, None].into_iter();
        let mut g = Guarded::new(b.capture, Box::new(move || checks.next().unwrap()));
        let d = g.displays()[0].id;
        let plan = CapturePlan { region: g.display_bounds(d).unwrap(), keep: None, windows: None };
        assert_eq!(g.grab(d, &plan).unwrap_err(), HELD);
        assert!(g.grab(d, &plan).is_ok());
    }

    #[test]
    fn the_guard_refuses_the_grab_with_the_reason() {
        let (b, _h) = freefall_client_core::fakes::backends(None);
        let on = Rc::new(Cell::new(false));
        let o = on.clone();
        let mut g = Guarded::new(b.capture, Box::new(move || o.get().then_some(HELD)));
        let d = g.displays()[0].id;
        let bounds = g.display_bounds(d).unwrap();
        let plan = CapturePlan { region: bounds, keep: None, windows: None };
        assert!(g.grab(d, &plan).is_ok());
        on.set(true);
        assert_eq!(g.grab(d, &plan).unwrap_err(), HELD);
        on.set(false);
        assert!(g.grab(d, &plan).is_ok());
    }
    #[test]
    fn windows_are_hidden_only_while_a_grab_runs_and_never_when_the_model_may_see_them() {
        let mut s = Shield::default();
        assert!(!s.track(7, false), "outside a grab the window is visible to capture");
        assert!(!s.track(8, true), "the model may see this one even during a grab");
        assert_eq!(s.start_grab(), vec![7], "only the window the model may not see is hidden");
        s.report(7, true, true);
        assert_eq!(s.held(|_| Some(true)), None);
        assert_eq!(s.end_grab().len(), 2, "every window is visible to capture again");
        assert_eq!(s.held(|_| Some(true)), None, "a refusal only counts during the grab");
        // A refused hide holds frames while the grab runs (S8/S11c).
        s.start_grab();
        s.report(7, true, false);
        assert_eq!(s.held(|_| Some(true)), Some(HELD));
        assert_eq!(s.held(|_| Some(false)), None, "not on screen: nothing to see");
        s.end_grab();
        assert_eq!(s.held(|_| Some(true)), None);
        // A destroyed window is forgotten: only the window the model may see
        // is left, so nothing needs hiding.
        s.forget(7);
        assert!(s.start_grab().is_empty(), "no stale handle left over");
        s.end_grab();
    }

    #[test]
    fn a_grab_with_no_visible_window_to_hide_keeps_the_cached_frame() {
        let mut s = Shield::default();
        s.track(7, false);
        let first = s.start_grab();
        assert_eq!(first, vec![7]);
        s.end_grab();
        // Even if a window handle is gone, the grab still starts and ends.
        s.track(99, true);
        assert!(s.start_grab().contains(&7));
        s.end_grab();
    }

    /// N5 through the guard: the backend's note on the last grab (which
    /// windows the password scan blacked out) reaches the session's log.
    #[test]
    fn the_guard_passes_the_backend_note_on() {
        struct Noting(Box<dyn Capture>, Option<String>);
        impl Capture for Noting {
            fn displays(&self) -> Vec<DisplayInfo> {
                self.0.displays()
            }
            fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
                self.0.display_bounds(display)
            }
            fn windows(&self) -> Vec<WindowInfo> {
                self.0.windows()
            }
            fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
                self.0.grab(display, plan)
            }
            fn take_note(&mut self) -> Option<String> {
                self.1.take()
            }
        }
        let (b, _h) = freefall_client_core::fakes::backends(None);
        let noted = Noting(b.capture, Some("password scan: blacked out: Chrome_WidgetWin_1".into()));
        let mut g = Guarded::new(Box::new(noted), Box::new(|| None));
        assert_eq!(g.take_note().as_deref(), Some("password scan: blacked out: Chrome_WidgetWin_1"));
        assert_eq!(g.take_note(), None);
    }
}
