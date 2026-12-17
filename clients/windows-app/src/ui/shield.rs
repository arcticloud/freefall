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
