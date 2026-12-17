//! Whether a click came from the mouse or from a program, and which click.
//! The panel's confirmation buttons live in WebView2, whose input arrives
//! in another process, so the page cannot tell a `SendInput` click (the
//! agent's own, in Drive mode) from a real one: `event.isTrusted` is true
//! for both. The tray icon's notifications come from Explorer and say
//! nothing about where the click came from either.
//!
//! A low-level mouse hook on a thread of its own records every button
//! press and release: its injected flag, where and when. The shell then
//! asks for one complete click (S14e): pressed and released by the mouse,
//! both inside the window that reports it, released moments ago, and not
//! used for an earlier answer. A new confirmation forgets every click made
//! before it ([`reset`]).

#![allow(dead_code)]

use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Edge {
    at: f64,
    pt: (i32, i32),
    injected: bool,
}

/// One button's last press and release.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Last {
    down: Option<Edge>,
    up: Option<Edge>,
    /// The release was already taken as an answer.
    used: bool,
}

/// What the hook saw (pure: the hook feeds it, tests drive it directly).
#[derive(Debug, Default)]
pub struct Witness {
    left: Last,
    right: Last,
}

/// `[left, top, right, bottom]`, screen pixels, right and bottom exclusive.
pub type Area = [i32; 4];

fn inside(a: &Area, (x, y): (i32, i32)) -> bool {
    x >= a[0] && x < a[2] && y >= a[1] && y < a[3]
}

impl Witness {
    fn last(&mut self, b: Button) -> &mut Last {
        match b {
            Button::Left => &mut self.left,
            Button::Right => &mut self.right,
        }
    }

    /// A press (`down`) or release of `b` at `pt`, `at` seconds.
    pub fn on_button(&mut self, b: Button, down: bool, injected: bool, pt: (i32, i32), at: f64) {
        let l = self.last(b);
        let e = Some(Edge { at, pt, injected });
        if down {
            *l = Last { down: e, up: None, used: false };
        } else {
            l.up = e;
            l.used = false;
        }
    }

    /// Forget every click so far: a new question appeared.
    pub fn reset(&mut self) {
        *self = Witness::default();
    }

    /// The last click of `b` counts once: pressed then released by the
    /// mouse (neither edge posted by a program), both inside `area` when
    /// one is given, released at most `max_age` seconds before `now`.
    pub fn take(&mut self, b: Button, area: Option<&Area>, now: f64, max_age: f64) -> bool {
        let l = self.last(b);
        let (Some(d), Some(u)) = (l.down, l.up) else { return false };
        let ok = !l.used
            && !d.injected
            && !u.injected
            && d.at <= u.at
            && now >= u.at
            && now - u.at <= max_age
            && area.is_none_or(|a| inside(a, d.pt) && inside(a, u.pt));
        if ok {
            l.used = true;
        }
        ok
    }
}

static WITNESS: Mutex<Witness> = Mutex::new(Witness {
    left: Last { down: None, up: None, used: false },
    right: Last { down: None, up: None, used: false },
});

fn witness() -> std::sync::MutexGuard<'static, Witness> {
    WITNESS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A click answers a page or the tray only this soon after its release.
pub const MAX_AGE: f64 = 1.5;

/// Forget the clicks so far (a new confirmation is shown).
pub fn reset() {
    witness().reset();
}

/// The hook runs (when it does not, nothing counts as a real click).
pub fn watching() -> bool {
    imp::running()
}

/// One real click of `b` inside `area`, just now; true once per click.
pub fn take_real_click(b: Button, area: Option<&Area>) -> bool {
    imp::running() && witness().take(b, area, imp::now(), MAX_AGE)
}

/// Start the hook thread (once per process); `stop` ends it at exit.
pub fn start() {
    imp::start();
}

pub fn stop() {
    imp::stop();
}

#[cfg(windows)]
mod imp {
    use super::Button;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::Instant;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, LLMHF_INJECTED, LLMHF_LOWER_IL_INJECTED, MSG, MSLLHOOKSTRUCT,
        PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    };

    static CLOCK: OnceLock<Instant> = OnceLock::new();
    static RUNNING: AtomicBool = AtomicBool::new(false);
    static STARTED: AtomicBool = AtomicBool::new(false);
    static THREAD: AtomicU32 = AtomicU32::new(0);

    pub fn now() -> f64 {
        CLOCK.get_or_init(Instant::now).elapsed().as_secs_f64()
    }

    pub fn running() -> bool {
        RUNNING.load(Ordering::SeqCst)
    }

    unsafe extern "system" fn proc_(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code >= 0 {
            let edge = match wp.0 as u32 {
                WM_LBUTTONDOWN => Some((Button::Left, true)),
                WM_LBUTTONUP => Some((Button::Left, false)),
                WM_RBUTTONDOWN => Some((Button::Right, true)),
                WM_RBUTTONUP => Some((Button::Right, false)),
                _ => None,
            };
            if let Some((b, down)) = edge {
                // SAFETY: for WH_MOUSE_LL, lParam points at an MSLLHOOKSTRUCT.
                let info = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
                let injected = info.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0;
                // Never block the system's mouse: a contended lock (the UI
                // thread reading for a moment) records nothing, which can
                // only make a click not count.
                if let Ok(mut w) = super::WITNESS.try_lock() {
                    w.on_button(b, down, injected, (info.pt.x, info.pt.y), now());
                }
            }
        }
        // SAFETY: passes the event on unchanged.
        unsafe { CallNextHookEx(None, code, wp, lp) }
    }

    pub fn start() {
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        now();
        let spawned = std::thread::Builder::new().name("heffy-click-witness".into()).spawn(|| {
            // SAFETY: the hook is set and removed on this thread, which runs
            // the message loop it needs.
            unsafe {
                let module = GetModuleHandleW(None).ok();
                let hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(proc_), module.map(Into::into), 0) {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("heffy: mouse hook: {e}");
                        return;
                    }
                };
                THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
                RUNNING.store(true, Ordering::SeqCst);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                RUNNING.store(false, Ordering::SeqCst);
                let _ = UnhookWindowsHookEx(hook);
            }
        });
        if let Err(e) = spawned {
            eprintln!("heffy: mouse hook thread: {e}");
        }
    }

    pub fn stop() {
        let t = THREAD.swap(0, Ordering::SeqCst);
        if t != 0 {
            // SAFETY: ends the hook thread's message loop; it unhooks itself.
            unsafe {
                let _ = PostThreadMessageW(t, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn now() -> f64 {
        0.0
    }
    pub fn running() -> bool {
        false
    }
    pub fn start() {}
    pub fn stop() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: Area = [1000, 500, 1400, 1100];

    fn click(w: &mut Witness, b: Button, injected: (bool, bool), pt: (i32, i32), at: f64) {
        w.on_button(b, true, injected.0, pt, at);
        w.on_button(b, false, injected.1, pt, at + 0.08);
    }

    /// S14e: the answer is tied to one real click in the panel, used once.
    #[test]
    fn a_real_click_in_the_window_counts_once() {
        let mut w = Witness::default();
        click(&mut w, Button::Left, (false, false), (1200, 900), 10.0);
        assert!(w.take(Button::Left, Some(&PANEL), 10.2, MAX_AGE));
        assert!(!w.take(Button::Left, Some(&PANEL), 10.3, MAX_AGE), "one click, one answer");
    }

    #[test]
    fn a_posted_press_or_release_never_counts() {
        let mut w = Witness::default();
        for inj in [(true, false), (false, true), (true, true)] {
            click(&mut w, Button::Left, inj, (1200, 900), 10.0);
            assert!(!w.take(Button::Left, Some(&PANEL), 10.2, MAX_AGE), "{inj:?}");
        }
        // A real press followed by a posted one: the posted one is the last.
        click(&mut w, Button::Left, (false, false), (1200, 900), 20.0);
        click(&mut w, Button::Left, (true, true), (1200, 900), 20.1);
        assert!(!w.take(Button::Left, Some(&PANEL), 20.3, MAX_AGE));
    }

    #[test]
    fn a_click_elsewhere_old_or_from_before_the_question_does_not_count() {
        let mut w = Witness::default();
        // The person clicked in another app; the agent then answers in the page.
        click(&mut w, Button::Left, (false, false), (100, 100), 10.0);
        assert!(!w.take(Button::Left, Some(&PANEL), 10.2, MAX_AGE), "outside the panel");
        click(&mut w, Button::Left, (false, false), (1200, 900), 10.0);
        assert!(!w.take(Button::Left, Some(&PANEL), 12.0, MAX_AGE), "too long ago");
        // A real click in the panel, then a second question: it is not an answer to it.
        click(&mut w, Button::Left, (false, false), (1200, 900), 30.0);
        w.reset();
        assert!(!w.take(Button::Left, Some(&PANEL), 30.2, MAX_AGE));
        // Dragged in from outside.
        w.on_button(Button::Left, true, false, (10, 10), 40.0);
        w.on_button(Button::Left, false, false, (1200, 900), 40.1);
        assert!(!w.take(Button::Left, Some(&PANEL), 40.2, MAX_AGE));
        // Buttons are separate; no area means anywhere.
        click(&mut w, Button::Right, (false, false), (5, 5), 50.0);
        assert!(!w.take(Button::Left, None, 50.2, MAX_AGE));
        assert!(w.take(Button::Right, None, 50.2, MAX_AGE));
    }
}
