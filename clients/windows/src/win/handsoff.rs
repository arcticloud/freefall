//! Drive mode without the person's pointer: a planned single left click is
//! pressed through UI Automation (Invoke, Toggle, SelectionItem) when the
//! control under the point takes that pattern and the pattern does what the
//! click would; typed text sets the focused field's value where that equals
//! typing. The rules are in `crate::handsoff` (pure, tested on any OS); this
//! reads the live elements and calls the pattern. Anything unsure returns
//! None and the caller clicks or types for real, as before.
//!
//! Every safety check of a real click has already run when this is called
//! (`WinInput::drive`): never Heffy's own windows or its pill, Private mode
//! on the target only, no held modifier. Here the element must also belong
//! to the window a real click would land on, in the app in front.

use freefall_client_core::privacy::TargetBinding;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement, IUIAutomationInvokePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern, UIA_InvokePatternId,
    UIA_SelectionItemPatternId, UIA_TogglePatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{BSTR, Interface};

use super::probe;
use crate::handsoff::{self, FocusField, HitElement};
use crate::uia::UiaAct;

/// UIA calls give up after this long: a hung app falls back to real input
/// within it instead of stalling the task.
const CONNECT_MS: u32 = 300;
const TRANSACTION_MS: u32 = 400;

#[derive(Default)]
pub struct HandsOff {
    uia: Option<IUIAutomation>,
    /// The field this client set by value last, and what it set: typing
    /// goes on at its end only while it still holds exactly that.
    last_set: Option<(IUIAutomationElement, String)>,
}

fn client() -> Option<IUIAutomation> {
    // SAFETY: COM is initialized (MTA) on the session thread by win::init.
    unsafe {
        let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        uia.SetConnectionTimeout(CONNECT_MS).ok()?;
        uia.SetTransactionTimeout(TRANSACTION_MS).ok()?;
        uia.cast().ok()
    }
}

/// The pids an element of window `h` may have: the window's, and for a
/// Store app's frame the content's (`probe::owner_of`).
fn pids_of(h: HWND) -> [u32; 2] {
    [probe::pid_of(h), probe::owner_of(h).0]
}

fn bound(pid: u32, target: Option<TargetBinding>) -> bool {
    target.is_none_or(|t| pid == t.pid && probe::start_time(pid) == Some(t.start_time))
}

impl HandsOff {
    fn uia(&mut self) -> Option<IUIAutomation> {
        if self.uia.is_none() {
            self.uia = client();
        }
        self.uia.clone()
    }

    /// The element a real click at (x, y) presses and the pattern that does
    /// the same, or None.
    fn plan_press(&mut self, x: f64, y: f64, target: Option<TargetBinding>) -> Option<(IUIAutomationElement, UiaAct)> {
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        let uia = self.uia()?;
        let pt = POINT {
            x: x.floor() as i32,
            y: y.floor() as i32,
        };
        // The window a real click lands on, seen through Heffy's click-through overlay.
        let window = probe::window_at(pt.x, pt.y, false);
        if window.0.is_null() || probe::is_own_window(window) || crate::pillguard::covers(x, y) {
            return None;
        }
        // SAFETY: a plain read.
        let front = unsafe { GetForegroundWindow() };
        let pids = pids_of(window);
        // Only in the app in front: a real click would bring another one forward first.
        if front.0.is_null() || probe::is_own_window(front) || !pids_of(front).iter().any(|p| pids.contains(p)) {
            return None;
        }
        // SAFETY: UIA client calls on this thread; every result is checked.
        unsafe {
            let e = uia.ElementFromPoint(pt).ok()?;
            let pid = e.CurrentProcessId().ok()? as u32;
            if pid == 0 || !pids.contains(&pid) || probe::is_own_pid(pid) || !bound(pid, target) {
                return None;
            }
            let walker = uia.ControlViewWalker().ok()?;
            let mut chain: Vec<(IUIAutomationElement, HitElement)> = Vec::new();
            let mut at = Some(e);
            while let Some(el) = at.take() {
                if chain.len() >= 3 || el.CurrentProcessId().ok() != Some(pid as i32) {
                    break;
                }
                let r = el.CurrentBoundingRectangle().ok()?;
                let hit = HitElement {
                    control_type: el.CurrentControlType().map(|c| c.0).unwrap_or(0),
                    is_password: el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true),
                    is_enabled: el.CurrentIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
                    rect: [
                        r.left as f64,
                        r.top as f64,
                        (r.right - r.left) as f64,
                        (r.bottom - r.top) as f64,
                    ],
                    patterns: super::ax::WinAx::patterns(&el),
                };
                at = walker.GetParentElement(&el).ok();
                chain.push((el, hit));
            }
            let hits: Vec<HitElement> = chain.iter().map(|(_, h)| h.clone()).collect();
            let (i, act) = handsoff::press(&hits, (x, y))?;
            Some((chain.swap_remove(i).0, act))
        }
    }

    /// Would a single left click at (x, y) be pressed without the pointer?
    pub fn would_press(&mut self, x: f64, y: f64, target: Option<TargetBinding>) -> bool {
        self.plan_press(x, y, target).is_some()
    }

    /// Press without the pointer, or None to click for real.
    pub fn press(&mut self, x: f64, y: f64, target: Option<TargetBinding>) -> Option<Result<&'static str, String>> {
        self.last_set = None;
        let (e, act) = self.plan_press(x, y, target)?;
        // SAFETY: pattern calls on a live element checked above.
        let done = unsafe {
            match act {
                UiaAct::Invoke => e
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .and_then(|p| p.Invoke()),
                UiaAct::Toggle => e
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .and_then(|p| p.Toggle()),
                UiaAct::Select => e
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .and_then(|p| p.Select()),
                _ => return None,
            }
        };
        // A pattern that failed did nothing: click for real instead.
        done.ok().map(|_| Ok("ax-press"))
    }

    /// The focused field, read as `handsoff::type_text` needs it.
    fn focused(&mut self, target: Option<TargetBinding>) -> Option<(IUIAutomationElement, FocusField)> {
        let uia = self.uia()?;
        // SAFETY: plain reads and UIA client calls on this thread.
        unsafe {
            let front = GetForegroundWindow();
            if front.0.is_null() || probe::is_own_window(front) {
                return None;
            }
            let e = uia.GetFocusedElement().ok()?;
            let pid = e.CurrentProcessId().ok()? as u32;
            if pid == 0 || !pids_of(front).contains(&pid) || probe::is_own_pid(pid) || !bound(pid, target) {
                return None;
            }
            let is_password = e.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true);
            let value = e
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .ok();
            let field = FocusField {
                control_type: e.CurrentControlType().map(|c| c.0).unwrap_or(0),
                is_password,
                has_value: value.is_some(),
                read_only: value
                    .as_ref()
                    .and_then(|p| p.CurrentIsReadOnly().ok())
                    .map(|b| b.as_bool())
                    .unwrap_or(true),
                // Never read from a password field.
                current: if is_password {
                    None
                } else {
                    value.as_ref().and_then(|p| p.CurrentValue().ok()).map(|v| v.to_string())
                },
            };
            Some((e, field))
        }
    }

    /// What this client set in `e` last, when `e` is that same element.
    fn set_in(&self, uia: &IUIAutomation, e: &IUIAutomationElement) -> Option<String> {
        let (last, value) = self.last_set.as_ref()?;
        // SAFETY: a UIA comparison of two live elements.
        unsafe { uia.CompareElements(last, e) }
            .is_ok_and(|b| b.as_bool())
            .then(|| value.clone())
    }

    fn plan_type(&mut self, text: &str, target: Option<TargetBinding>) -> Option<(IUIAutomationElement, String)> {
        let (e, field) = self.focused(target)?;
        let uia = self.uia()?;
        let last = self.set_in(&uia, &e);
        match handsoff::type_text(&field, text, last.as_deref())? {
            UiaAct::SetValue(v) => Some((e, v)),
            _ => None,
        }
    }

    /// Would typing `text` set the focused field's value?
    pub fn would_type(&mut self, text: &str, target: Option<TargetBinding>) -> bool {
        self.plan_type(text, target).is_some()
    }

    /// Set the value, or None to type for real.
    pub fn type_text(&mut self, text: &str, target: Option<TargetBinding>) -> Option<Result<&'static str, String>> {
        let Some((e, value)) = self.plan_type(text, target) else {
            self.last_set = None;
            return None;
        };
        // SAFETY: ValuePattern on the live, focused, non-password field checked above.
        let done = unsafe {
            e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .and_then(|p| p.SetValue(&BSTR::from(value.as_str())))
        };
        match done {
            Ok(()) => {
                self.last_set = Some((e, value));
                Some(Ok("ax-value"))
            }
            Err(_) => {
                self.last_set = None;
                None
            }
        }
    }

    /// Any other line ran: typing no longer goes on where this client left it.
    pub fn forget(&mut self) {
        self.last_set = None;
    }
}
