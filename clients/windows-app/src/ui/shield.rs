//! Heffy's own windows stay out of screen capture (`WDA_EXCLUDEFROMCAPTURE`)
//! unless the user lets the model see Heffy. When Windows refuses that for
//! a window on screen, the window would show in the frames, and a page could
//! then lead the agent to its Settings or its Yes. So frames are held: the
//! capture refuses to grab while such a window shows, and the session's
//! frame-hold report (S8) tells the user why and ends the task if it lasts
//! (S11c).

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use freefall_client_core::backend::{Capture, Frame};
use freefall_client_core::privacy::{CapturePlan, TargetBinding, WindowInfo};
use freefall_client_core::protocol::DisplayInfo;

/// Why frames are held, as the panel and `client.state` say it.
pub const HELD: &str = "Heffy could not hide its own window from screen capture, so no frames go to the model.";

/// The windows Windows would not hide from capture.
#[derive(Debug, Default)]
pub struct Shield {
    open: HashSet<isize>,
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

/// Keeps `hwnd` out of screen capture unless `visible`, and remembers a
/// refusal so frames are held while that window shows.
#[cfg(windows)]
pub fn set_affinity(hwnd: windows::Win32::Foundation::HWND, visible: bool) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE};
    let aff = if visible { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE };
    // SAFETY: a plain call on a window of this process.
    let r = unsafe { SetWindowDisplayAffinity(hwnd, aff) };
    lock().report(hwnd.0 as isize, !visible, r.is_ok());
    r.map_err(|e| format!("SetWindowDisplayAffinity: {e}"))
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

/// The capture with the check in front of every grab.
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
        if let Some(why) = (self.held)() {
            return Err(why.into());
        }
        self.inner.grab(display, plan)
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
}
