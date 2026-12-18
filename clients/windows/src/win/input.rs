//! Input. Background mode: window messages posted to the bound target only
//! (the window under the point, or the target's focused window), checked
//! against the target's pid and start time; the pointer never moves.
//! Drive mode: SendInput records tagged with EVENT_TAG in dwExtraInfo,
//! refused while the user holds a modifier (keys the agent holds aside), kept
//! on the target's window in Private mode; what the agent holds is tracked
//! and released (`keys::drive`, `Input::release_all`).

use std::time::Duration;

use freefall_client_core::backend::Input;
use freefall_client_core::open::{OpenOutcome, OpenRequest};
use freefall_client_core::plan::{self, Held, PlannedEvent};
use freefall_client_core::privacy::TargetBinding;
use freefall_client_core::protocol::Mode;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEINPUT, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowThreadProcessId,
    PostMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use super::{monitor, probe};
use crate::background::{self, Msg};
use crate::handsoff::{Hands as _, Next};
use crate::keys::{self, EXTRA_INFO, Record};
use crate::winlist;

/// Holds what the agent holds down in drive mode, so the modifier guard
/// skips it and `release_all` lets go of it.
#[derive(Default)]
pub struct WinInput {
    held: Held,
    /// Drive mode clicks and typing through UI Automation where that is
    /// the same as real input (`crate::handsoff`).
    hands: super::handsoff::HandsOff,
    /// The session let the person's mouse moves pass for the next post: it
    /// must not use the pointer (`Input::require_hands_off`).
    require: bool,
    /// Where `open` looks for apps; None: this backend does not open.
    pub opener: Option<super::open::OpenConfig>,
}

impl WinInput {
    /// The judgements `ax` made, which hands-off steps are bound to.
    pub fn judging(mut self, judged: crate::handsoff::SharedJudged) -> WinInput {
        self.hands.judged = judged;
        self
    }

    /// Input that also opens apps, folders and links (`open` lines).
    pub fn with_open(cfg: super::open::OpenConfig) -> WinInput {
        WinInput {
            opener: Some(cfg),
            ..Default::default()
        }
    }
}

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("input: {what}: {e}")
}

/// The window is the bound instance's (same pid, same start time).
fn owned_by(h: HWND, target: TargetBinding) -> bool {
    !h.0.is_null() && probe::pid_of(h) == target.pid && probe::start_time(target.pid) == Some(target.start_time)
}

/// The target's control that takes keys: the thread's focus window; when
/// that is null (the app is in the background, so Windows reports no
/// focus), the caret's window, then the thread's active window, then the
/// topmost window. Each candidate must belong to the target.
fn focus_window(target: TargetBinding) -> Result<HWND, String> {
    let windows = probe::windows();
    let top = winlist::paint_order(&windows, target)
        .last()
        .map(|(h, _)| probe::hwnd(*h))
        .ok_or("off_target_window")?;
    // A Store app's input thread is its CoreWindow's, not the frame host's.
    let top = probe::hwnd(probe::owner_of(top).1);
    // SAFETY: plain queries on a window of the target.
    unsafe {
        let thread = GetWindowThreadProcessId(top, None);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let candidates = if GetGUIThreadInfo(thread, &mut gui).is_ok() {
            [gui.hwndFocus, gui.hwndCaret, gui.hwndActive].map(|h| h.0 as isize)
        } else {
            [0; 3]
        };
        let h = probe::hwnd(winlist::first_window(&candidates, top.0 as isize));
        if !owned_by(h, target) {
            return Err("off_target_window".into());
        }
        Ok(h)
    }
}

fn post(h: HWND, msg: u32, wparam: usize, lparam: isize) -> Result<(), String> {
    // SAFETY: PostMessageW copies the values; the window was checked to be the target's.
    unsafe { PostMessageW(Some(h), msg, WPARAM(wparam), LPARAM(lparam)) }.map_err(err("post"))
}

fn background(events: &[PlannedEvent], target: TargetBinding) -> Result<&'static str, String> {
    let msgs = background::messages(events)?;
    let mut focus: Option<HWND> = None;
    for m in msgs {
        match m {
            Msg::Mouse { msg, x, y, wparam } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                // Through Freefall's own overlay; checked before use.
                let h = probe::window_at(screen.x, screen.y, true);
                if !owned_by(h, target) {
                    return Err("off_target_window".into());
                }
                let mut client = screen;
                // SAFETY: valid window and out pointer.
                unsafe {
                    let _ = ScreenToClient(h, &mut client);
                }
                post(h, msg, wparam, background::point_lparam(client.x, client.y))?;
            }
            Msg::Wheel { msg, x, y, delta } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                let h = probe::window_at(screen.x, screen.y, true);
                if !owned_by(h, target) {
                    return Err("off_target_window".into());
                }
                post(
                    h,
                    msg,
                    ((delta as u16) as usize) << 16,
                    background::point_lparam(screen.x, screen.y),
                )?;
            }
            Msg::Key { msg, vk } => {
                let h = match focus {
                    Some(h) => h,
                    None => *focus.insert(focus_window(target)?),
                };
                // SAFETY: a pure mapping call.
                let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) };
                let extended = keys::EXTENDED_VKS.contains(&vk);
                post(h, msg, vk as usize, background::key_lparam(msg, scan, extended))?;
            }
            Msg::Char { unit } => {
                let h = match focus {
                    Some(h) => h,
                    None => *focus.insert(focus_window(target)?),
                };
                post(h, background::WM_CHAR, unit as usize, 1)?;
            }
            Msg::Sleep { ms } => std::thread::sleep(Duration::from_millis(ms)),
        }
    }
    Ok("pid-events")
}

fn input(r: &Record) -> Option<INPUT> {
    Some(match *r {
        Record::Mouse { dx, dy, data, flags } => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data as u32,
                    dwFlags: MOUSE_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Key { vk, scan, flags } => INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: KEYBD_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Sleep { .. } => return None,
    })
}

/// One SendInput call; returns how many records Windows accepted.
fn send(records: &[Record]) -> usize {
    let inputs: Vec<INPUT> = records.iter().filter_map(input).collect();
    if inputs.is_empty() {
        return records.len();
    }
    // SAFETY: a slice of fully initialized INPUT records.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) as usize }
}

/// The virtual screen and the foreground thread's keyboard layout.
fn screen_and_layout() -> (keys::VirtualScreen, HKL) {
    // SAFETY: system metrics and the foreground thread's layout are plain reads.
    unsafe {
        let screen = [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ];
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        (screen, GetKeyboardLayout(thread))
    }
}

fn layout_fn(layout: HKL) -> impl Fn(char) -> Option<i16> {
    move |c| {
        let mut units = [0u16; 2];
        // SAFETY: VkKeyScanExW is a pure lookup in the layout.
        (c.encode_utf16(&mut units).len() == 1).then(|| unsafe { VkKeyScanExW(units[0], layout) })
    }
}

impl WinInput {
    /// Every check of real input: no modifier the person holds, never
    /// Heffy's own windows or pill, and in Private mode only the target's
    /// window. Read fresh on every call: the reads UI Automation makes
    /// between two calls can take a while, and the person may have moved on.
    fn checks(held: &Held, events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<(), String> {
        // SAFETY: GetAsyncKeyState only reads key state.
        keys::modifier_guard(&|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0, &keys::held_vks(held))?;
        let mut cursor = POINT::default();
        // SAFETY: plain reads; results are checked before use.
        let (cursor, front) = unsafe {
            let _ = GetCursorPos(&mut cursor);
            (cursor, GetForegroundWindow())
        };
        let cursor = (cursor.x as f64, cursor.y as f64);
        // The window under each point, through Freefall's click-through
        // overlay (a real click passes through it; its confirm pill does not).
        let at = |x: f64, y: f64| probe::window_at(x.floor() as i32, y.floor() as i32, false);
        // Every mode: never Freefall's own windows or its brain's (H1), nor
        // on or near a waiting confirmation pill, click-through or not (U3-4).
        let own_at = |x: f64, y: f64| probe::is_own_window(at(x, y)) || crate::pillguard::covers(x, y);
        keys::require_not_own(events, cursor, &own_at, probe::is_own_window(front))?;
        if let Some(target) = target {
            let (_, layout) = screen_and_layout();
            // Private mode: no system shortcut leaves the bound app (S11a),
            // keys judged on the layout they are sent with (N2).
            keys::require_no_system_keys(events, held, &layout_fn(layout))?;
            // Private mode: the pointer and the keys stay on the bound app,
            // as in background mode. Checked before anything is sent.
            let on_target = |x: f64, y: f64| owned_by(at(x, y), target);
            keys::require_on_target(events, cursor, &on_target, owned_by(front, target))?;
        }
        Ok(())
    }

    fn drive(&mut self, events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<&'static str, String> {
        let held = &self.held;
        // What the person does while the slow calls below run (a key, a click,
        // a scroll, Esc twice) is counted from here: any of it stops the step
        // before the next call that changes anything, and the step has one
        // time cap (`handsoff::STEP_MS`).
        let (input, now) = (monitor::user_input_count, std::time::Instant::now);
        let budget = crate::handsoff::Budget::new(&input, &now);
        let guard = || {
            budget.check()?;
            Self::checks(held, events, target)
        };
        guard()?;
        self.hands.set_deadline(budget.deadline());
        // Every check of real input passed: where UI Automation does exactly
        // what this click or this typing would, it does it and the person's
        // pointer and keyboard stay theirs (`crate::handsoff`). The checks run
        // again after its slow reads and before each call that changes
        // anything, and right before real input. A pattern call that may have
        // acted, or a promised step that now needs the pointer, stops here:
        // never repeated with real input.
        match crate::handsoff::step(&mut self.hands, events, target, held.is_empty(), self.require, &guard) {
            Next::Done(via) => return Ok(via),
            Next::Stop(why) => return Err(why),
            Next::Real => {}
        }
        // Real input. The checks run once more in the geometry it is sent
        // with: read here, held steady across the check, used to convert the
        // points (a monitor that arrives meanwhile sends nothing).
        let screen = keys::steady_screen(&|| screen_and_layout().0, &guard)?;
        let layout = screen_and_layout().1;
        // Checked again before each typed character after the first (#939
        // review): Esc, a takeover, a held modifier or another window in
        // front stops the line within one pause.
        let user_input = monitor::user_input_count;
        // SAFETY: GetAsyncKeyState only reads key state.
        let modifiers =
            |held: &Held| keys::modifier_guard(&|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0, &keys::held_vks(held));
        // SAFETY: a plain read.
        let front = || unsafe { GetForegroundWindow() }.0 as isize;
        // Typing stops the moment Freefall itself comes to the front.
        let on_target = |w: isize| {
            let h = HWND(w as *mut _);
            !probe::is_own_window(h) && target.is_none_or(|t| owned_by(h, t))
        };
        let mut watch = keys::TypingWatch::new(&user_input, &modifiers, &front, &on_target);
        keys::drive(
            events,
            screen,
            &layout_fn(layout),
            &mut self.held,
            &mut send,
            &mut |ms| std::thread::sleep(Duration::from_millis(ms)),
            &mut |ms, held| {
                std::thread::sleep(Duration::from_millis(ms));
                watch.check(held)
            },
        )?;
        Ok("hid-events")
    }
}

impl Input for WinInput {
    fn name(&self) -> &'static str {
        "win32"
    }

    fn hands_off(&mut self, events: &[PlannedEvent], mode: Mode, target: Option<TargetBinding>) -> bool {
        if mode != Mode::Drive || !self.held.is_empty() {
            return false;
        }
        match events {
            [PlannedEvent::Unicode { text }] => self.hands.would_type(text, target),
            _ => plan::single_left_click(events).is_some_and(|(x, y)| self.hands.would_press(x, y, target)),
        }
    }

    fn require_hands_off(&mut self, on: bool) {
        self.require = on;
    }

    fn reads_pointer(&self) -> bool {
        true
    }

    fn pointer_position(&self) -> Option<[f64; 2]> {
        let mut p = POINT::default();
        // SAFETY: a valid out pointer.
        unsafe { GetCursorPos(&mut p) }.ok()?;
        Some([p.x as f64, p.y as f64])
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        match mode {
            Mode::Background => background(events, target.ok_or("no_target_app")?),
            Mode::Drive => self.drive(events, target),
            Mode::DryRun | Mode::Guide => Err("bad_command: nothing is posted in this mode".into()),
        }
    }

    fn held(&self) -> Vec<String> {
        self.held.names()
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::release_records)
    }

    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::let_go_records)
    }

    fn can_open(&self) -> bool {
        self.opener.is_some()
    }

    fn open(&mut self, req: &OpenRequest) -> Result<OpenOutcome, String> {
        match &self.opener {
            Some(cfg) => super::open::open(cfg, req),
            None => Err(freefall_client_core::open::UNSUPPORTED.into()),
        }
    }
}

type Records = fn(&Held, keys::VirtualScreen, &dyn Fn(char) -> Option<i16>) -> Vec<keys::Record>;

impl WinInput {
    fn release_with(&mut self, records_for: Records) -> Result<Vec<String>, String> {
        if self.held.is_empty() {
            return Ok(Vec::new());
        }
        let names = self.held.names();
        let (screen, layout) = screen_and_layout();
        let records = records_for(&self.held, screen, &layout_fn(layout));
        // Forget them either way: retrying a blocked release would only repeat.
        self.held.clear();
        if send(&records) < records.len() {
            return Err(format!("input: Windows blocked releasing {}", names.join(", ")));
        }
        Ok(names)
    }
}
