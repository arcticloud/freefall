//! Drive mode without the person's pointer: a planned single left click is
//! pressed through UI Automation (Invoke, Toggle, SelectionItem) when the
//! control under the point takes that pattern and the pattern does what the
//! click would; typed text sets the focused field's value where that equals
//! typing. The rules are in `crate::handsoff` (pure, tested on any OS); this
//! reads the live elements and calls the pattern.
//!
//! What a click does besides pressing is done too: a control a click would
//! focus gets the keyboard focus first (checked, else nothing is pressed),
//! and after a value is set the caret goes to its end, where typing leaves it
//! (checked, else the step stops). Before any pattern call: `Attempt::Skip`
//! and the caller may click or type for real. After one that failed or timed
//! out: `Attempt::Uncertain`, never repeated with real input.
//!
//! Reading what a click would hit is one cached request for the element and
//! its two nearest ancestors, under a hard total deadline (`PLAN_MS`, each
//! call capped at `READ_MS`): a hung app costs the step a few hundred
//! milliseconds at most.
//!
//! Every safety check of a real click has already run when this is called
//! (`WinInput::drive`): never Heffy's own windows or its pill, Private mode
//! on the target only, no held modifier. Here the element must also belong
//! to the window a real click would land on, in the app in front.

use std::time::{Duration, Instant};

use freefall_client_core::privacy::TargetBinding;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement, IUIAutomationInvokePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTextPattern, IUIAutomationTogglePattern,
    IUIAutomationValuePattern, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, UIA_BoundingRectanglePropertyId,
    UIA_ControlTypePropertyId, UIA_InvokePatternId, UIA_IsEnabledPropertyId, UIA_IsInvokePatternAvailablePropertyId,
    UIA_IsKeyboardFocusablePropertyId, UIA_IsPasswordPropertyId, UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_IsTextPatternAvailablePropertyId, UIA_IsTogglePatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId, UIA_PROPERTY_ID, UIA_ProcessIdPropertyId, UIA_SelectionItemPatternId,
    UIA_TextPatternId, UIA_TogglePatternId, UIA_ValueIsReadOnlyPropertyId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::BSTR;

use super::{monitor, probe};
use crate::handsoff::{
    self, Attempt, Bind, ElementId, FocusField, Guard, Hands, HitElement, PressOps, SharedJudged, TypeOps,
};
use crate::uia::{Patterns, UiaAct};

const CONNECT_MS: u32 = 100;
/// One read gives up after this long.
const READ_MS: u32 = 100;
/// No read starts after this long from the first: with `READ_MS`, reading
/// what a click would hit ends within about `PLAN_MS + READ_MS`.
const PLAN_MS: u64 = 250;
/// The pattern call itself: long enough for a slow handler, and a call that
/// runs past it is `Uncertain`, never repeated.
const ACT_MS: u32 = 1000;

/// What the cached request holds for each element of the hit chain.
const HIT_PROPS: [UIA_PROPERTY_ID; 9] = [
    UIA_ControlTypePropertyId,
    UIA_IsPasswordPropertyId,
    UIA_IsEnabledPropertyId,
    UIA_BoundingRectanglePropertyId,
    UIA_ProcessIdPropertyId,
    UIA_IsKeyboardFocusablePropertyId,
    UIA_IsInvokePatternAvailablePropertyId,
    UIA_IsTogglePatternAvailablePropertyId,
    UIA_IsSelectionItemPatternAvailablePropertyId,
];
/// What it holds for the focused field (never its value: that is read after,
/// and never for a password field).
const FIELD_PROPS: [UIA_PROPERTY_ID; 6] = [
    UIA_ControlTypePropertyId,
    UIA_IsPasswordPropertyId,
    UIA_ProcessIdPropertyId,
    UIA_IsValuePatternAvailablePropertyId,
    UIA_ValueIsReadOnlyPropertyId,
    UIA_IsTextPatternAvailablePropertyId,
];

struct Client {
    uia: IUIAutomation2,
    hit: IUIAutomationCacheRequest,
    field: IUIAutomationCacheRequest,
}

#[derive(Default)]
pub struct HandsOff {
    client: Option<Client>,
    /// The field this client set by value last, and what it set: typing
    /// goes on at its end only while it still holds exactly that.
    last_set: Option<(IUIAutomationElement, String, u64)>,
    /// When the step now running must be over (`handsoff::STEP_MS`): every
    /// call that may change something is capped by what is left until then.
    deadline: Option<Instant>,
    /// What `ax.at` and the focus reports judged (`WinAx` writes it): the
    /// element a press or typed text acts on must be that one (G2-4).
    pub judged: SharedJudged,
}

fn client() -> Option<Client> {
    // SAFETY: COM is initialized (MTA) on the session thread by win::init.
    unsafe {
        let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        uia.SetConnectionTimeout(CONNECT_MS).ok()?;
        uia.SetTransactionTimeout(READ_MS).ok()?;
        let request = |props: &[UIA_PROPERTY_ID]| -> Option<IUIAutomationCacheRequest> {
            let c = uia.CreateCacheRequest().ok()?;
            for p in props {
                c.AddProperty(*p).ok()?;
            }
            Some(c)
        };
        Some(Client {
            hit: request(&HIT_PROPS)?,
            field: request(&FIELD_PROPS)?,
            uia,
        })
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

/// A cached boolean; unreadable gives `unknown`.
///
/// # Safety
/// A cached read on an element of this thread's client.
unsafe fn cached_bool(e: &IUIAutomationElement, id: UIA_PROPERTY_ID, unknown: bool) -> bool {
    unsafe { e.GetCachedPropertyValue(id) }
        .ok()
        .and_then(|v: VARIANT| bool::try_from(&v).ok())
        .unwrap_or(unknown)
}

/// Before each read: None once the deadline has passed.
fn in_time(deadline: Instant) -> Option<()> {
    (Instant::now() < deadline).then_some(())
}

/// The element from one cached request, read as `handsoff::press` needs it.
///
/// # Safety
/// Cached reads on an element of this thread's client.
unsafe fn hit_of(e: &IUIAutomationElement) -> Option<HitElement> {
    unsafe {
        let r = e.CachedBoundingRectangle().ok()?;
        Some(HitElement {
            control_type: e.CachedControlType().map(|c| c.0).unwrap_or(0),
            is_password: e.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true),
            is_enabled: e.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
            rect: [
                r.left as f64,
                r.top as f64,
                (r.right - r.left) as f64,
                (r.bottom - r.top) as f64,
            ],
            patterns: Patterns {
                invoke: cached_bool(e, UIA_IsInvokePatternAvailablePropertyId, false),
                toggle: cached_bool(e, UIA_IsTogglePatternAvailablePropertyId, false),
                selection_item: cached_bool(e, UIA_IsSelectionItemPatternAvailablePropertyId, false),
                ..Default::default()
            },
            // Unknown: treat as focusable, so the focus must be moved and checked.
            focusable: cached_bool(e, UIA_IsKeyboardFocusablePropertyId, true),
        })
    }
}

/// An element's runtime id (empty when the provider gives none).
///
/// # Safety
/// A UIA call on a live element of this thread's client.
unsafe fn runtime_id(e: &IUIAutomationElement) -> Vec<i32> {
    use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound};
    unsafe {
        let Ok(psa) = e.GetRuntimeId() else {
            return Vec::new();
        };
        if psa.is_null() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let (Ok(lo), Ok(hi)) = (SafeArrayGetLBound(psa, 1), SafeArrayGetUBound(psa, 1)) {
            for i in lo..=hi.min(lo + 64) {
                let mut v = 0i32;
                if SafeArrayGetElement(psa, &i, (&mut v as *mut i32).cast()).is_ok() {
                    out.push(v);
                }
            }
        }
        let _ = SafeArrayDestroy(psa);
        out
    }
}

/// The identity of `e` for binding what was judged to what is acted on: its
/// runtime id, its rectangle and its process, all read live.
///
/// # Safety
/// UIA calls on a live element of this thread's client.
pub(super) unsafe fn element_id(e: &IUIAutomationElement) -> Option<ElementId> {
    unsafe {
        let r = e.CurrentBoundingRectangle().ok()?;
        Some(ElementId {
            runtime_id: runtime_id(e),
            rect: [r.left, r.top, r.right - r.left, r.bottom - r.top],
            pid: e.CurrentProcessId().ok()? as u32,
        })
    }
}

/// The same identity of an element read with the hit request (its rectangle
/// and process are cached there; only the runtime id is a call of its own).
///
/// # Safety
/// UIA calls on an element of this thread's client built with `HIT_PROPS`.
unsafe fn element_id_cached(e: &IUIAutomationElement) -> Option<ElementId> {
    unsafe {
        let r = e.CachedBoundingRectangle().ok()?;
        Some(ElementId {
            runtime_id: runtime_id(e),
            rect: [r.left, r.top, r.right - r.left, r.bottom - r.top],
            pid: e.CachedProcessId().ok()? as u32,
        })
    }
}

/// The identity of the focused field read with the field request (its
/// process is cached; the rectangle and runtime id are calls of their own).
///
/// # Safety
/// UIA calls on an element of this thread's client built with `FIELD_PROPS`.
unsafe fn element_id_cached_field(e: &IUIAutomationElement) -> Option<ElementId> {
    unsafe {
        let r = e.CurrentBoundingRectangle().ok()?;
        Some(ElementId {
            runtime_id: runtime_id(e),
            rect: [r.left, r.top, r.right - r.left, r.bottom - r.top],
            pid: e.CachedProcessId().ok()? as u32,
        })
    }
}

/// The pixel a real click lands on, as the key of what was judged there.
fn pixel(x: f64, y: f64) -> (i32, i32) {
    (x.floor() as i32, y.floor() as i32)
}

impl HandsOff {
    fn client(&mut self) -> Option<&Client> {
        if self.client.is_none() {
            self.client = client();
        }
        self.client.as_ref()
    }

    /// The element a real click at (x, y) presses, the pattern that does the
    /// same, and whether the click would focus it; None when nothing should
    /// be pressed without the pointer or the app does not answer in time.
    fn plan_press(
        &mut self,
        x: f64,
        y: f64,
        target: Option<TargetBinding>,
    ) -> Option<(IUIAutomationElement, UiaAct, bool, ElementId)> {
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        // The pixel a real click lands on (`keys::absolute`).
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
        let deadline = Instant::now() + Duration::from_millis(PLAN_MS);
        let c = self.client()?;
        // SAFETY: UIA client calls on this thread, each capped at READ_MS;
        // every result is checked.
        unsafe {
            let e = c.uia.ElementFromPointBuildCache(pt, &c.hit).ok()?;
            let pid = e.CachedProcessId().ok()? as u32;
            if pid == 0 || !pids.contains(&pid) || probe::is_own_pid(pid) || !bound(pid, target) {
                return None;
            }
            // Who is at the point, as the safety checks read it (`WinAx::at`).
            let found = element_id_cached(&e)?;
            let mut chain = vec![(e.clone(), hit_of(&e)?)];
            // Ancestors only matter under a Text or an Image (`handsoff::press`).
            let wrapped = |t: i32| [crate::uia::control::TEXT, crate::uia::control::IMAGE].contains(&t);
            if wrapped(chain[0].1.control_type) {
                in_time(deadline)?;
                let walker = c.uia.ControlViewWalker().ok()?;
                let mut at = e;
                while chain.len() < 3 {
                    in_time(deadline)?;
                    let Ok(p) = walker.GetParentElementBuildCache(&at, &c.hit) else {
                        break;
                    };
                    if p.CachedProcessId().ok() != Some(pid as i32) {
                        break;
                    }
                    chain.push((p.clone(), hit_of(&p)?));
                    at = p;
                }
            }
            let hits: Vec<HitElement> = chain.iter().map(|(_, h)| h.clone()).collect();
            let (i, act) = handsoff::press(&hits, (x, y))?;
            let (el, hit) = chain.swap_remove(i);
            Some((el, act, hit.focusable, found))
        }
    }

    /// Would a single left click at (x, y) be pressed without the pointer?
    pub fn would_press(&mut self, x: f64, y: f64, target: Option<TargetBinding>) -> bool {
        // Only where `ax.at` judged this very element: a press without that
        // is a real click at the pixel, which is what the checks looked at.
        self.plan_press(x, y, target)
            .is_some_and(|(_, _, _, found)| self.bound_press(x, y, &found) == Bind::Same)
    }

    fn bound_press(&self, x: f64, y: f64, found: &ElementId) -> Bind {
        handsoff::bind(self.judged.borrow().point(pixel(x, y)), found)
    }

    /// Give `e` the keyboard focus, as a click would, and check it landed.
    /// Nothing is pressed yet, so a miss lets a real click do it instead.
    ///
    /// # Safety
    /// UIA client calls on this thread on a live element.
    unsafe fn focus(&self, e: &IUIAutomationElement) -> bool {
        let Some(c) = self.client.as_ref() else {
            return false;
        };
        unsafe {
            e.SetFocus().is_ok()
                && c.uia
                    .GetFocusedElement()
                    .and_then(|f| c.uia.CompareElements(&f, e))
                    .is_ok_and(|b| b.as_bool())
        }
    }

    /// What is left of the step, for the cap of the next call.
    fn left(&self) -> Duration {
        self.deadline
            .map_or(Duration::from_millis(ACT_MS as u64), |d| d.saturating_duration_since(Instant::now()))
    }

    /// Cap the next UI Automation call at `ACT_MS`, and at what is left of
    /// the step if that is less.
    fn cap(&self) {
        if let Some(c) = self.client.as_ref() {
            // SAFETY: a plain setter on this thread's client.
            let _ = unsafe { c.uia.SetTransactionTimeout(handsoff::call_cap_ms(ACT_MS, self.left())) };
        }
    }

    /// Run `call` with the longer cap (`cap`), then back to `READ_MS`.
    fn acting<T>(&self, call: impl FnOnce() -> T) -> T {
        self.cap();
        let out = call();
        if let Some(c) = self.client.as_ref() {
            // SAFETY: a plain setter on this thread's client.
            let _ = unsafe { c.uia.SetTransactionTimeout(READ_MS) };
        }
        out
    }

    /// Press without the pointer.
    pub fn press(&mut self, x: f64, y: f64, target: Option<TargetBinding>, guard: Guard) -> Attempt {
        self.last_set = None;
        let Some((e, act, focusable, found)) = self.plan_press(x, y, target) else {
            return Attempt::Skip;
        };
        // What the gate and the person were told about is what is pressed: the
        // control found now must be the one `ax.at` judged for this point, by
        // runtime id, rectangle and process. Else nothing is pressed this way.
        if self.bound_press(x, y, &found) != Bind::Same {
            return Attempt::Skip;
        }
        let mut ops = PressCalls {
            me: self,
            e,
            act,
            at: (x, y),
            found,
            pattern: None,
        };
        handsoff::press_sequence(&mut ops, focusable, guard)
    }

    /// The focused field, read as `handsoff::type_text` needs it.
    fn focused(&mut self, target: Option<TargetBinding>) -> Option<(IUIAutomationElement, FocusField)> {
        // SAFETY: plain reads and UIA client calls on this thread, each capped at READ_MS.
        unsafe {
            let front = GetForegroundWindow();
            if front.0.is_null() || probe::is_own_window(front) {
                return None;
            }
            let c = self.client()?;
            let e = c.uia.GetFocusedElementBuildCache(&c.field).ok()?;
            let pid = e.CachedProcessId().ok()? as u32;
            if pid == 0 || !pids_of(front).contains(&pid) || probe::is_own_pid(pid) || !bound(pid, target) {
                return None;
            }
            let is_password = e.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true);
            let has_value = cached_bool(&e, UIA_IsValuePatternAvailablePropertyId, false);
            let field = FocusField {
                control_type: e.CachedControlType().map(|c| c.0).unwrap_or(0),
                is_password,
                has_value,
                read_only: cached_bool(&e, UIA_ValueIsReadOnlyPropertyId, true),
                // Never read from a password field.
                current: if is_password || !has_value {
                    None
                } else {
                    e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                        .and_then(|p| p.CurrentValue())
                        .ok()
                        .map(|v| v.to_string())
                },
                has_text: cached_bool(&e, UIA_IsTextPatternAvailablePropertyId, false),
                caret_at_end: !is_password && Self::caret_is_at_end(&e).unwrap_or(false),
            };
            Some((e, field))
        }
    }

    /// The caret is in the text with nothing selected, at its end: where
    /// typing would put the next character.
    ///
    /// # Safety
    /// UIA calls on this thread on a live element.
    unsafe fn caret_is_at_end(e: &IUIAutomationElement) -> windows::core::Result<bool> {
        unsafe {
            let text = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?;
            let sel = text.GetSelection()?;
            if sel.Length()? != 1 {
                return Ok(false);
            }
            let caret = sel.GetElement(0)?;
            let all = text.DocumentRange()?;
            Ok(
                caret.CompareEndpoints(TextPatternRangeEndpoint_Start, &caret, TextPatternRangeEndpoint_End)? == 0
                    && caret.CompareEndpoints(TextPatternRangeEndpoint_End, &all, TextPatternRangeEndpoint_End)? == 0,
            )
        }
    }

    /// What this client set in `e` last, when `e` is that same element.
    fn set_in(&self, e: &IUIAutomationElement) -> Option<String> {
        let (last, value, input) = self.last_set.as_ref()?;
        // The person typed, clicked or scrolled since: where the caret is now is unknown.
        if !handsoff::last_set_stands(*input, monitor::user_input_count()) {
            return None;
        }
        let c = self.client.as_ref()?;
        // SAFETY: a UIA comparison of two live elements.
        unsafe { c.uia.CompareElements(last, e) }
            .is_ok_and(|b| b.as_bool())
            .then(|| value.clone())
    }

    /// The field, the value to set, what the field held when it was read
    /// (None for a field whose text is not read) and who it is.
    fn plan_type(
        &mut self,
        text: &str,
        target: Option<TargetBinding>,
    ) -> Option<(IUIAutomationElement, String, Option<String>, ElementId)> {
        let (e, field) = self.focused(target)?;
        let last = self.set_in(&e);
        // SAFETY: live reads on an element of this thread's client.
        let id = unsafe { element_id_cached_field(&e) }?;
        match handsoff::type_text(&field, text, last.as_deref())? {
            UiaAct::SetValue(v) => Some((e, v, field.current, id)),
            _ => None,
        }
    }

    fn bound_field(&self, found: &ElementId) -> Bind {
        handsoff::bind(self.judged.borrow().focus(), found)
    }

    /// Would typing `text` set the focused field's value, the field the last
    /// focus report judged?
    pub fn would_type(&mut self, text: &str, target: Option<TargetBinding>) -> bool {
        self.plan_type(text, target).is_some_and(|(_, _, _, id)| self.bound_field(&id) == Bind::Same)
    }

    /// Put the caret at the end of `e`'s text, where typing leaves it, and
    /// check it is there. `guard` runs right before the selection is
    /// changed, and each call is capped by what is left of the step.
    ///
    /// # Safety
    /// UIA calls on this thread on a live element.
    unsafe fn caret_to_end(&self, e: &IUIAutomationElement, guard: Guard) -> windows::core::Result<bool> {
        let late = || self.left().is_zero();
        let timed_out = || windows::core::Error::from(windows::Win32::Foundation::RPC_E_TIMEOUT);
        let refused = |why: String| windows::core::Error::new(windows::Win32::Foundation::E_ABORT, why);
        unsafe {
            self.cap();
            let text = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?;
            self.cap();
            let end = text.DocumentRange()?;
            self.cap();
            end.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &end, TextPatternRangeEndpoint_End)?;
            // The person may have selected text while these calls ran: that
            // selection stays theirs.
            guard().map_err(refused)?;
            if late() {
                return Err(timed_out());
            }
            self.cap();
            end.Select()?;
            if late() {
                return Err(timed_out());
            }
            self.cap();
            let all = text.DocumentRange()?;
            self.cap();
            let sel = text.GetSelection()?;
            self.cap();
            if sel.Length()? != 1 {
                return Ok(false);
            }
            self.cap();
            let caret = sel.GetElement(0)?;
            self.cap();
            let at_start = caret.CompareEndpoints(TextPatternRangeEndpoint_Start, &all, TextPatternRangeEndpoint_End)?;
            self.cap();
            let at_end = caret.CompareEndpoints(TextPatternRangeEndpoint_End, &all, TextPatternRangeEndpoint_End)?;
            Ok(at_start == 0 && at_end == 0)
        }
    }

    /// Set the value and put the caret at its end.
    pub fn type_text(&mut self, text: &str, target: Option<TargetBinding>, guard: Guard) -> Attempt {
        let Some((e, value, before, found)) = self.plan_type(text, target) else {
            self.last_set = None;
            return Attempt::Skip;
        };
        self.last_set = None;
        match self.bound_field(&found) {
            Bind::Same => {}
            // No focus report was read for it: real typing, as before.
            Bind::Unjudged => return Attempt::Skip,
            Bind::Differs(why) => {
                return Attempt::Refused(format!(
                    "off_target_element: the field to type into is not the one that was checked ({why})"
                ));
            }
        }
        // What the person has pressed by now, before any call that changes
        // something: input after this stops the step, and a later line sees
        // that this value is no longer the last thing in the field.
        let input_at_start = monitor::user_input_count();
        let mut ops = TypeCalls {
            me: self,
            e: e.clone(),
            value: value.clone(),
            before,
            found,
            pattern: None,
        };
        let done = handsoff::type_sequence(&mut ops, guard);
        if done == Attempt::Done("ax-value") {
            self.last_set = Some((e, value, input_at_start));
        }
        done
    }

    /// Any other line ran: typing no longer goes on where this client left it.
    pub fn forget(&mut self) {
        self.last_set = None;
    }
}

/// A press on a live element: what `handsoff::press_sequence` calls.
struct PressCalls<'a> {
    me: &'a HandsOff,
    e: IUIAutomationElement,
    act: UiaAct,
    at: (f64, f64),
    /// The element judged for this point: what stands there after the focus
    /// call must still be it.
    found: ElementId,
    pattern: Option<Pat>,
}

enum Pat {
    Invoke(IUIAutomationInvokePattern),
    Toggle(IUIAutomationTogglePattern),
    Select(IUIAutomationSelectionItemPattern),
}

impl PressOps for PressCalls<'_> {
    fn focus(&mut self) -> Result<bool, String> {
        // SAFETY: UIA calls on the live element checked by `plan_press`.
        Ok(self.me.acting(|| unsafe { self.me.focus(&self.e) }))
    }

    fn pattern(&mut self) -> bool {
        // Getting the pattern does nothing yet; only a failed call may have acted.
        // SAFETY: UIA calls on the live element checked by `plan_press`.
        self.pattern = self.me.acting(|| unsafe {
            match self.act {
                UiaAct::Invoke => self.e.GetCurrentPatternAs(UIA_InvokePatternId).ok().map(Pat::Invoke),
                UiaAct::Toggle => self.e.GetCurrentPatternAs(UIA_TogglePatternId).ok().map(Pat::Toggle),
                UiaAct::Select => self.e.GetCurrentPatternAs(UIA_SelectionItemPatternId).ok().map(Pat::Select),
                _ => None,
            }
        });
        if self.pattern.is_some() {
            // The focus call may have run the app's handlers and changed the
            // control: read it again now, live, before anything is pressed.
            // SAFETY: live properties of the element `plan_press` found.
            let now = unsafe {
                let enabled = self.e.CurrentIsEnabled().is_ok_and(|b| b.as_bool());
                let password = self.e.CurrentIsPassword().map_or(true, |b| b.as_bool());
                self.e.CurrentBoundingRectangle().ok().map(|r| {
                    handsoff::still_pressable(
                        enabled,
                        password,
                        [r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64],
                        self.at,
                    )
                })
            };
            // And it is still the element that is under the point, the one
            // that was judged, on screen: not something the focus call opened
            // over it.
            // SAFETY: live reads on this thread's client.
            let same = now == Some(true)
                && self.me.client.as_ref().is_some_and(|c| unsafe {
                    let under = c
                        .uia
                        .ElementFromPoint(POINT { x: self.at.0.floor() as i32, y: self.at.1.floor() as i32 })
                        .ok();
                    let offscreen = self.e.CurrentIsOffscreen().map_or(true, |b| b.as_bool());
                    !offscreen
                        && under
                            .as_ref()
                            .and_then(|u| element_id(u))
                            .is_some_and(|u| handsoff::bind(Some(&self.found), &u) == Bind::Same)
                });
            if !same {
                self.pattern = None;
            }
        }
        self.pattern.is_some()
    }

    fn call(&mut self) -> Result<(), String> {
        let Some(p) = &self.pattern else {
            return Err("no pattern".into());
        };
        // SAFETY: the pattern was taken from the live element above.
        let (r, what) = self.me.acting(|| unsafe {
            match p {
                Pat::Invoke(p) => (p.Invoke(), "Invoke"),
                Pat::Toggle(p) => (p.Toggle(), "Toggle"),
                Pat::Select(p) => (p.Select(), "Select"),
            }
        });
        r.map_err(|err| format!("{what} failed ({err})"))
    }
}

/// A value set on a live field: what `handsoff::type_sequence` calls.
struct TypeCalls<'a> {
    me: &'a HandsOff,
    e: IUIAutomationElement,
    value: String,
    /// What the field held when it was read; None: not read.
    before: Option<String>,
    /// The field that was judged.
    found: ElementId,
    pattern: Option<IUIAutomationValuePattern>,
}

impl TypeOps for TypeCalls<'_> {
    fn pattern(&mut self) -> bool {
        // SAFETY: UIA calls on the live, focused, non-password field checked by `plan_type`.
        self.pattern = self
            .me
            .acting(|| unsafe { self.e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }.ok());
        self.pattern.is_some()
    }

    fn still_there(&mut self) -> Result<(), String> {
        let Some(c) = self.me.client.as_ref() else {
            return Err("off_target_element: no UI Automation client".into());
        };
        // The field was read many calls ago: it must still be the focused
        // one, the one that was judged, and hold what the new text was built from.
        // SAFETY: plain live reads on this thread's client.
        unsafe {
            let focused = c.uia.GetFocusedElement().ok().and_then(|f| element_id(&f));
            if focused.is_none_or(|f| handsoff::bind(Some(&self.found), &f) != Bind::Same) {
                return Err("off_target_element: the field no longer has the focus, nothing was set".into());
            }
            if let Some(before) = &self.before {
                let now = self
                    .e
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|p| p.CurrentValue())
                    .ok()
                    .map(|v| v.to_string());
                if now.as_ref() != Some(before) {
                    return Err("off_target_element: the text of the field changed meanwhile, nothing was set".into());
                }
            }
        }
        Ok(())
    }

    fn set_value(&mut self) -> Result<(), String> {
        let Some(p) = &self.pattern else {
            return Err("no pattern".into());
        };
        // SAFETY: the pattern was taken from the live element above.
        self.me
            .acting(|| unsafe { p.SetValue(&BSTR::from(self.value.as_str())) })
            .map_err(|e| e.to_string())
    }

    fn caret_to_end(&mut self, guard: Guard) -> Result<bool, String> {
        // SAFETY: TextPattern on the live field.
        self.me
            .acting(|| unsafe { self.me.caret_to_end(&self.e, guard) })
            .map_err(|e| e.message())
    }
}

impl Hands for HandsOff {
    fn press(&mut self, x: f64, y: f64, target: Option<TargetBinding>, guard: Guard) -> Attempt {
        HandsOff::press(self, x, y, target, guard)
    }
    fn type_text(&mut self, text: &str, target: Option<TargetBinding>, guard: Guard) -> Attempt {
        HandsOff::type_text(self, text, target, guard)
    }
    fn forget(&mut self) {
        HandsOff::forget(self)
    }
    fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = Some(deadline);
    }
}
