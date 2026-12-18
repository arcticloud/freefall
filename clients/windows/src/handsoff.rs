//! Acting without the person's pointer in Drive mode, and the controls of
//! the window in front. Pure: the real backend (`win/handsoff.rs`,
//! `win/ax.rs`) reads these fields with UI Automation and hands them here,
//! so the rules are tested on any OS.
//!
//! A planned click is pressed through a pattern only when the pattern does
//! what that click would do: the control a real click lands on (the element
//! under the point, or the button, link, menu item, tab, row, cell, check
//! box or radio button around a text or an icon there, as `ax.at` names it
//! for the safety gate), enabled, not a password field, the point inside it,
//! in the app in front. A button, link or menu item is invoked; a check box
//! is toggled; a radio button, tab, list or tree item or cell is selected
//! (never invoked: invoking a list item opens it, a click only selects it).
//! Everything else is clicked for real, as before.
//!
//! Typed text sets the focused field's value only where that equals typing:
//! an edit field that is not read-only and not a password field and has a
//! text pattern (so the caret can be put at the end afterwards, where typing
//! leaves it), holding nothing yet or exactly the text this client set in it
//! last, and text without control characters (a Tab or a Return moves focus
//! or submits, which setting a value never does).
//!
//! Every check of real input is made again right before each call that
//! changes anything, and right before real input (`Guard`): the reads in
//! between can take a while, and the person may have changed windows,
//! entered Private mode's app boundary or pressed a modifier meanwhile.
//! Once the keyboard focus has been set, nothing counts as "not yet acted".
//!
//! Once a pattern call is made, it is never repeated with real input: a call
//! that fails or times out may have acted (a slow handler, a modal dialog),
//! so the step stops with `ax_uncertain` and the brain looks again. Real
//! input stands in only when nothing was called, and never when the session
//! promised the step would not use the pointer (`not_hands_off`).

use freefall_client_core::backend::{AX_UNCERTAIN, NOT_HANDS_OFF};
use freefall_client_core::controls::{self, Control};
use freefall_client_core::plan::{self, PlannedEvent};
use freefall_client_core::privacy::TargetBinding;

use crate::uia::{Patterns, UiaAct, control, role};

/// One element on the way up from the point a click lands on: the element
/// `ElementFromPoint` gives, then its ancestors, nearest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HitElement {
    pub control_type: i32,
    /// UIA IsPassword; unreadable counts as true.
    pub is_password: bool,
    pub is_enabled: bool,
    /// BoundingRectangle `[x, y, w, h]` in screen pixels.
    pub rect: [f64; 4],
    pub patterns: Patterns,
    /// IsKeyboardFocusable: a real click would also give it the keyboard
    /// focus, so pressing it without the pointer moves the focus there first.
    pub focusable: bool,
}

/// Which element of `chain` a real click at `at` presses and the pattern
/// that does the same, or None to click for real. The element is the one
/// the safety gate named (`uia::focus_report`): a Text or Image inside a
/// pressable control (one level of wrapper allowed) counts as that control.
pub fn press(chain: &[HitElement], at: (f64, f64)) -> Option<(usize, UiaAct)> {
    use control::*;
    let pressable = |t: i32| {
        matches!(
            t,
            BUTTON | SPLIT_BUTTON | HYPERLINK | MENU_ITEM | TAB_ITEM | LIST_ITEM | TREE_ITEM | DATA_ITEM | CHECK_BOX | RADIO_BUTTON
        )
    };
    let first = chain.first()?;
    let i = if [TEXT, IMAGE].contains(&first.control_type) {
        1 + chain.get(1..)?.iter().take(2).position(|a| pressable(a.control_type))?
    } else {
        0
    };
    let e = &chain[i];
    // A password field anywhere on the way, a disabled control, a point
    // outside it: a real click, so nothing differs from what was checked.
    if chain[..=i].iter().any(|x| x.is_password) || !e.is_enabled {
        return None;
    }
    let r = e.rect;
    if !(at.0 >= r[0] && at.1 >= r[1] && at.0 < r[0] + r[2] && at.1 < r[1] + r[3]) {
        return None;
    }
    let p = e.patterns;
    let act = match e.control_type {
        BUTTON | HYPERLINK | MENU_ITEM if p.invoke => UiaAct::Invoke,
        // A toggle button with no Invoke: a click flips it.
        BUTTON if p.toggle => UiaAct::Toggle,
        CHECK_BOX if p.toggle => UiaAct::Toggle,
        RADIO_BUTTON | TAB_ITEM | LIST_ITEM | TREE_ITEM | DATA_ITEM if p.selection_item => UiaAct::Select,
        // A split button's halves do different things; a menu item that only
        // expands, a combo box, a slider: a real click.
        _ => return None,
    };
    Some((i, act))
}

/// Which element UI Automation found, as far as it can be told: its runtime
/// id, the rectangle it covers and the process it belongs to. What `ax.at`
/// judged is bound to what is acted on by all three (G2-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementId {
    pub runtime_id: Vec<i32>,
    /// `[left, top, width, height]` in screen pixels.
    pub rect: [i32; 4],
    pub pid: u32,
}

/// Does what is found now stand for what was judged?
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bind {
    Same,
    /// Nothing was judged there: nothing to compare with.
    Unjudged,
    /// Something differs (or cannot be compared): why.
    Differs(&'static str),
}

/// Compare the judged element with the one found. A runtime id that either
/// side could not read cannot bind anything.
pub fn bind(judged: Option<&ElementId>, found: &ElementId) -> Bind {
    let Some(j) = judged else {
        return Bind::Unjudged;
    };
    if j.runtime_id.is_empty() || found.runtime_id.is_empty() {
        return Bind::Differs("the control has no runtime id to compare");
    }
    if j.pid != found.pid {
        return Bind::Differs("it belongs to another process");
    }
    if j.runtime_id != found.runtime_id {
        return Bind::Differs("it is another control");
    }
    if j.rect != found.rect {
        return Bind::Differs("the control moved or changed size");
    }
    Bind::Same
}

/// How many points `ax.at` judged are remembered.
const JUDGED_POINTS: usize = 8;

/// What the safety checks looked at: the element under each point `ax.at`
/// read, and the focused element of the last focus report. The client keeps
/// it for the step that acts, so that step can tell the element it is about
/// to press or type into from the one that was judged.
#[derive(Debug, Default)]
pub struct Judged {
    points: Vec<((i32, i32), ElementId)>,
    focus: Option<ElementId>,
}

impl Judged {
    pub fn note_point(&mut self, at: (i32, i32), id: ElementId) {
        self.points.retain(|(p, _)| *p != at);
        self.points.push((at, id));
        if self.points.len() > JUDGED_POINTS {
            self.points.remove(0);
        }
    }

    pub fn forget_point(&mut self, at: (i32, i32)) {
        self.points.retain(|(p, _)| *p != at);
    }

    /// The element judged at `at`. The point `ax.at` read and the point the
    /// click lands on are both a frame pixel turned into a global one, but
    /// by two functions that differ by the pixel's centre, so a point one
    /// pixel off still counts as the same one. This is not looser than it
    /// sounds: the element found live at the click is still bound by its
    /// runtime id, rectangle and process.
    pub fn point(&self, at: (i32, i32)) -> Option<&ElementId> {
        let near = |p: &(i32, i32)| (p.0 - at.0).abs() <= 1 && (p.1 - at.1).abs() <= 1;
        let exact = self.points.iter().find(|(p, _)| *p == at);
        exact
            .or_else(|| self.points.iter().rev().find(|(p, _)| near(p)))
            .map(|(_, id)| id)
    }

    pub fn note_focus(&mut self, id: Option<ElementId>) {
        self.focus = id;
    }

    pub fn focus(&self) -> Option<&ElementId> {
        self.focus.as_ref()
    }
}

/// The judgements the checks and the steps share on the session's thread.
pub type SharedJudged = std::rc::Rc<std::cell::RefCell<Judged>>;

/// Is the control `press` chose still one a click at `at` would press: enabled,
/// not a password field, and the point inside it? Read again live right
/// before the pattern call, after a slow `SetFocus` may have changed it (G5).
pub fn still_pressable(is_enabled: bool, is_password: bool, rect: [f64; 4], at: (f64, f64)) -> bool {
    is_enabled
        && !is_password
        && at.0 >= rect[0]
        && at.1 >= rect[1]
        && at.0 < rect[0] + rect[2]
        && at.1 < rect[1] + rect[3]
}

/// The focused element, read just before a `type` line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FocusField {
    pub control_type: i32,
    /// Unreadable counts as true.
    pub is_password: bool,
    pub has_value: bool,
    /// ValuePattern.IsReadOnly; unreadable counts as true.
    pub read_only: bool,
    /// ValuePattern.Value (never read for a password field).
    pub current: Option<String>,
    /// TextPattern: the caret can be put at the end after the value is set.
    pub has_text: bool,
    /// The caret is in the field with nothing selected, at the end of its
    /// text (read from the text pattern; unreadable counts as false). A
    /// value set there goes on where typing would.
    pub caret_at_end: bool,
}

/// What this client set in a field last stands only while the person has not
/// pressed a key, clicked or scrolled since (`recorded` and `now` are the
/// hooks' counts; `u64::MAX` is lost hooks).
pub fn last_set_stands(recorded: u64, now: u64) -> bool {
    now != u64::MAX && recorded == now
}

/// The longest value set by typing without the keyboard.
pub const MAX_SET_CHARS: usize = 2000;

/// SetValue with what the field will hold, when that equals typing `text`
/// into `f`; None to type for real. `last_set` is the value this client set
/// in this same element last (typing goes on at its end).
pub fn type_text(f: &FocusField, text: &str, last_set: Option<&str>) -> Option<UiaAct> {
    if f.control_type != control::EDIT || f.is_password || !f.has_value || f.read_only || !f.has_text {
        return None;
    }
    if text.is_empty() || text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return None;
    }
    // Typing replaces a selection and goes in at the caret; a set value goes
    // after the old text only when the caret is there and nothing is selected.
    if !f.caret_at_end {
        return None;
    }
    let current = f.current.as_deref()?;
    if !(current.is_empty() || last_set == Some(current)) {
        return None; // the caret could be anywhere in text it did not set
    }
    let value = format!("{current}{text}");
    (value.chars().count() <= MAX_SET_CHARS).then_some(UiaAct::SetValue(value))
}

/// One element of the window in front as the controls read gives it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listed {
    pub control_type: i32,
    pub name: String,
    /// `[x, y, w, h]` in screen pixels (global points: the client is
    /// per-monitor DPI aware).
    pub rect: [f64; 4],
    pub is_enabled: bool,
    /// Unreadable counts as true.
    pub is_password: bool,
    pub is_offscreen: bool,
    pub process_id: u32,
    pub children: Vec<Listed>,
}

/// The most controls one read keeps.
pub const MAX_CONTROLS: usize = 600;

/// The named controls of `root` the local target check and the numbers
/// choose from: an element of one of `pids` (the window's app; a Store
/// app's frame and content), on screen, with a role a click can choose.
/// A password field and everything under it, another process's subtree and
/// an offscreen subtree are left out whole. Never a value.
/// A control under a Document (a web page, a mail body) is marked
/// `content`: its name is whatever the page's author wrote.
pub fn list(root: &Listed, pids: &[u32]) -> Vec<Control> {
    fn walk(e: &Listed, pids: &[u32], in_doc: bool, out: &mut Vec<Control>) {
        if out.len() >= MAX_CONTROLS || e.is_password || e.is_offscreen || !pids.contains(&e.process_id) {
            return;
        }
        let r = role(e.control_type);
        let name = controls::clean_name(&e.name);
        if controls::ROLES.contains(&r) && !name.is_empty() && e.rect[2] > 0.0 && e.rect[3] > 0.0 {
            out.push(Control {
                role: r.to_string(),
                name,
                rect: e.rect,
                enabled: e.is_enabled,
                content: in_doc,
            });
        }
        let in_doc = in_doc || e.control_type == control::DOCUMENT;
        for c in &e.children {
            walk(c, pids, in_doc, out);
        }
    }
    let mut out = Vec::new();
    walk(root, pids, false, &mut out);
    out
}

/// The window the controls and numbers are about, from the root window in
/// front (`front`), whether that is one of Heffy's own (`own`, judged by
/// process only: cheap enough for every pump), the last other window
/// in front that a poll saw (`last`, kept here) and the newest other window
/// the system said came to the front (`event`, from the foreground event: a
/// window that was in front between two polls is still known). While
/// Heffy's panel is in front (the person typed the request there) it is the
/// window the person came from, as long as it is `alive`.
pub fn front_of(
    front: Option<isize>,
    own: bool,
    last: &mut Option<isize>,
    event: Option<isize>,
    alive: impl Fn(isize) -> bool,
) -> Option<isize> {
    match front {
        Some(w) if !own => {
            *last = Some(w);
            Some(w)
        }
        Some(_) => {
            if event.is_some() {
                *last = event;
            }
            last.filter(|w| alive(*w))
        }
        None => None,
    }
}

/// Every check real input must pass (modifiers held, Heffy's own windows and
/// pill, the Private target, the window in front), made now.
pub type Guard<'a> = &'a dyn Fn() -> Result<(), String>;

/// The longest a step without the pointer may take from the first read to the
/// last call. Each UI Automation call has a cap of its own; this is the cap on
/// all of them together, checked before every call that changes anything.
pub const STEP_MS: u64 = 2500;

/// What the person can do while the slow UI Automation calls run: press a key
/// or a button, scroll, press Esc twice. The hooks count that; the count at
/// the start is compared before each call that changes anything, so a key
/// pressed during a slow `SetFocus` stops the step before the press.
pub struct Budget<'a> {
    /// The count of the person's key and button presses and scrolls
    /// (`u64::MAX` once the hooks are lost).
    pub user_input: &'a dyn Fn() -> u64,
    pub now: &'a dyn Fn() -> std::time::Instant,
    at_start: u64,
    started: std::time::Instant,
}

impl<'a> Budget<'a> {
    /// Takes the count and the time now: create it right after the person's
    /// input was last read, before the first UI Automation read.
    pub fn new(user_input: &'a dyn Fn() -> u64, now: &'a dyn Fn() -> std::time::Instant) -> Self {
        Budget {
            at_start: user_input(),
            started: now(),
            user_input,
            now,
        }
    }

    /// When the step's time is up.
    pub fn deadline(&self) -> std::time::Instant {
        self.started + std::time::Duration::from_millis(STEP_MS)
    }

    /// Ok while the step may go on.
    pub fn check(&self) -> Result<(), String> {
        let input = (self.user_input)();
        if input == u64::MAX {
            return Err("interrupted: the input hooks are lost".into());
        }
        if input != self.at_start {
            return Err("interrupted: user input while Heffy was pressing".into());
        }
        if (self.now)().saturating_duration_since(self.started) > std::time::Duration::from_millis(STEP_MS) {
            return Err("slow_app: the app took too long to answer".into());
        }
        Ok(())
    }
}

/// The cap for one UI Automation call that may change something: its own
/// `act_ms`, and never more than what is left of the step, so the calls of one
/// step cannot add up past `STEP_MS` (at least 1 ms: 0 means no cap).
pub fn call_cap_ms(act_ms: u32, left: std::time::Duration) -> u32 {
    (left.as_millis().min(u128::from(act_ms)) as u32).max(1)
}

/// What one try at a step without the pointer came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Attempt {
    /// A check failed before anything was changed: that error, nothing sent.
    Refused(String),
    /// Nothing was called: not a control a pattern presses the way a click
    /// would, another app, a field whose caret cannot be placed, or no
    /// answer within the time cap.
    Skip,
    /// Done through UI Automation; the `observed.via` it reports.
    Done(&'static str),
    /// A pattern call failed or timed out after it was made: it may have
    /// acted. Never repeated.
    Uncertain(String),
}

/// What `WinInput::drive` does with a batch after asking the hands.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// Real input, as before.
    Real,
    /// Acted without the pointer.
    Done(&'static str),
    /// Stop with this recoverable error; nothing more is sent.
    Stop(String),
}

/// The live side of [`step`]: `win/handsoff.rs` on Windows, a fake in tests.
pub trait Hands {
    fn press(&mut self, x: f64, y: f64, target: Option<TargetBinding>, guard: Guard) -> Attempt;
    fn type_text(&mut self, text: &str, target: Option<TargetBinding>, guard: Guard) -> Attempt;
    /// Typing no longer goes on where this client left it.
    fn forget(&mut self);
    /// When this step's time is up: every call of the step is capped by what
    /// is left until then.
    fn set_deadline(&mut self, _deadline: std::time::Instant) {}
}

/// A Drive batch, after every check of real input passed: a single left
/// click or a typed text goes to `hands`; real input only when they called
/// nothing, and never when `required` (the session promised this batch
/// would not use the pointer and let the person's mouse moves pass). `guard`
/// is every check of real input, made again after the hands' slow reads and
/// right before real input is sent.
pub fn step(
    hands: &mut impl Hands,
    events: &[PlannedEvent],
    target: Option<TargetBinding>,
    nothing_held: bool,
    required: bool,
    guard: Guard,
) -> Next {
    let attempt = if !nothing_held {
        Attempt::Skip
    } else {
        match events {
            [PlannedEvent::Unicode { text }] => hands.type_text(text, target, guard),
            _ => match plan::single_left_click(events) {
                Some((x, y)) => hands.press(x, y, target, guard),
                None => Attempt::Skip,
            },
        }
    };
    match attempt {
        Attempt::Done(via) => Next::Done(via),
        Attempt::Refused(why) => {
            hands.forget();
            Next::Stop(why)
        }
        Attempt::Uncertain(why) => {
            hands.forget();
            Next::Stop(format!("{AX_UNCERTAIN}: {why}; it may have acted, look at the screen again"))
        }
        Attempt::Skip if required => {
            hands.forget();
            Next::Stop(format!(
                "{NOT_HANDS_OFF}: the control changed before Heffy could press it without the pointer"
            ))
        }
        Attempt::Skip => {
            hands.forget();
            // The reads above took time: real input stands only if every
            // check still holds now.
            match guard() {
                Ok(()) => Next::Real,
                Err(why) => Next::Stop(why),
            }
        }
    }
}

/// The calls a press makes on a live element, in `press_sequence`'s order.
pub trait PressOps {
    /// Give the control the keyboard focus, as a click would: whether it landed.
    fn focus(&mut self) -> Result<bool, String>;
    /// Get the pattern that does the press: false when it is not there.
    fn pattern(&mut self) -> bool;
    /// The press itself (Invoke, Toggle or Select).
    fn call(&mut self) -> Result<(), String>;
}

/// A press through a pattern: `guard` before the first call that changes
/// anything and again right before the press. Once the focus has been set
/// (or tried: a slow `SetFocus` may land late) the step has acted, so from
/// then on nothing is a clean `Skip` or `Refused`: it is `Uncertain` and the
/// brain looks again.
pub fn press_sequence(ops: &mut impl PressOps, focusable: bool, guard: Guard) -> Attempt {
    if let Err(why) = guard() {
        return Attempt::Refused(why);
    }
    let mut acted = false;
    if focusable {
        acted = true;
        match ops.focus() {
            Ok(true) => {}
            Ok(false) => return Attempt::Uncertain("the control did not take the keyboard focus".into()),
            Err(e) => return Attempt::Uncertain(format!("SetFocus failed ({e})")),
        }
    }
    let stop = |why: String| {
        if acted {
            Attempt::Uncertain(format!("{why} after the focus moved"))
        } else {
            Attempt::Refused(why)
        }
    };
    if !ops.pattern() {
        return if acted {
            Attempt::Uncertain("the control gave no pattern after the focus moved".into())
        } else {
            Attempt::Skip
        };
    }
    if let Err(why) = guard() {
        return stop(why);
    }
    match ops.call() {
        Ok(()) => Attempt::Done("ax-press"),
        Err(why) => Attempt::Uncertain(why),
    }
}

/// The calls a typed text makes on a live field, in `type_sequence`'s order.
pub trait TypeOps {
    /// Get the value pattern: false when it is not there.
    fn pattern(&mut self) -> bool;
    /// Right before the value is set, read live: is this still the field that
    /// was judged and does it still hold what the new text was built from?
    /// An Err means nothing was changed.
    fn still_there(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn set_value(&mut self) -> Result<(), String>;
    /// Put the caret at the end of the text and check it is there. `guard`
    /// runs right before the call that moves the selection: if the person
    /// selected text meanwhile, it must not be unselected.
    fn caret_to_end(&mut self, guard: Guard) -> Result<bool, String>;
}

/// Typing by value: `guard` before the value is set and again before the
/// caret is moved (once the value is set the step has acted).
pub fn type_sequence(ops: &mut impl TypeOps, guard: Guard) -> Attempt {
    if let Err(why) = guard() {
        return Attempt::Refused(why);
    }
    if !ops.pattern() {
        return Attempt::Skip;
    }
    if let Err(why) = guard() {
        return Attempt::Refused(why);
    }
    if let Err(why) = ops.still_there() {
        return Attempt::Refused(why);
    }
    if let Err(e) = ops.set_value() {
        return Attempt::Uncertain(format!("SetValue failed ({e})"));
    }
    if let Err(why) = guard() {
        return Attempt::Uncertain(format!("{why} after the value was set"));
    }
    match ops.caret_to_end(guard) {
        Ok(true) => Attempt::Done("ax-value"),
        Ok(false) => Attempt::Uncertain("the text was set but the caret could not be put at its end".into()),
        Err(e) => Attempt::Uncertain(format!("the text was set but the caret could not be put at its end ({e})")),
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use control::*;

    fn hit(control_type: i32, rect: [f64; 4], p: Patterns) -> HitElement {
        HitElement {
            control_type,
            is_password: false,
            is_enabled: true,
            rect,
            patterns: p,
            focusable: true,
        }
    }
    const R: [f64; 4] = [100.0, 100.0, 80.0, 30.0];
    const AT: (f64, f64) = (140.0, 115.0);
    fn invoke() -> Patterns {
        Patterns { invoke: true, ..Default::default() }
    }
    fn toggle() -> Patterns {
        Patterns { toggle: true, ..Default::default() }
    }
    fn select() -> Patterns {
        Patterns { selection_item: true, ..Default::default() }
    }

    #[test]
    fn a_button_link_or_menu_item_is_invoked_like_a_click() {
        for t in [BUTTON, HYPERLINK, MENU_ITEM] {
            assert_eq!(press(&[hit(t, R, invoke())], AT), Some((0, UiaAct::Invoke)));
        }
        assert_eq!(press(&[hit(BUTTON, R, toggle())], AT), Some((0, UiaAct::Toggle)), "a toggle button");
        assert_eq!(press(&[hit(CHECK_BOX, R, toggle())], AT), Some((0, UiaAct::Toggle)));
    }

    #[test]
    fn rows_cells_tabs_and_radios_are_selected_never_invoked() {
        // Invoking a file in Explorer opens it; a single click only selects it.
        let both = Patterns { invoke: true, selection_item: true, ..Default::default() };
        for t in [LIST_ITEM, TREE_ITEM, DATA_ITEM, TAB_ITEM, RADIO_BUTTON] {
            assert_eq!(press(&[hit(t, R, both)], AT), Some((0, UiaAct::Select)), "{t}");
            assert_eq!(press(&[hit(t, R, select())], AT), Some((0, UiaAct::Select)), "{t}");
            assert_eq!(press(&[hit(t, R, invoke())], AT), None, "{t}: no Select, a real click");
        }
    }

    #[test]
    fn text_or_an_icon_inside_a_control_presses_that_control_as_the_gate_named_it() {
        let label = hit(TEXT, [110.0, 105.0, 40.0, 20.0], Patterns::default());
        let button = hit(BUTTON, R, invoke());
        assert_eq!(press(&[label.clone(), button.clone()], AT), Some((1, UiaAct::Invoke)));
        let wrapper = hit(50026, R, Patterns::default()); // a group between them
        assert_eq!(press(&[label.clone(), wrapper.clone(), button.clone()], AT), Some((2, UiaAct::Invoke)));
        // Two wrappers: the gate did not name the button, so neither do we.
        assert_eq!(press(&[label.clone(), wrapper.clone(), wrapper, button], AT), None);
        assert_eq!(press(&[label], AT), None, "bare text: a real click");
    }

    #[test]
    fn anything_unsure_is_a_real_click() {
        assert_eq!(press(&[], AT), None);
        let mut off = hit(BUTTON, R, invoke());
        off.is_enabled = false;
        assert_eq!(press(&[off], AT), None, "disabled");
        let mut pw = hit(EDIT, R, Patterns::default());
        pw.is_password = true;
        assert_eq!(press(&[pw], AT), None);
        assert_eq!(press(&[hit(BUTTON, R, invoke())], (99.0, 115.0)), None, "the point is outside it");
        assert_eq!(press(&[hit(SPLIT_BUTTON, R, invoke())], AT), None, "a split button's halves differ");
        assert_eq!(press(&[hit(EDIT, R, Patterns { value: true, ..Default::default() })], AT), None, "a field: focus by click");
        assert_eq!(press(&[hit(COMBO_BOX, R, invoke())], AT), None);
        assert_eq!(press(&[hit(BUTTON, R, Patterns { expand_collapse: true, ..Default::default() })], AT), None);
        assert_eq!(press(&[hit(MENU_ITEM, R, Patterns { default_action: true, ..Default::default() })], AT), None);
        let mut secret_inside = hit(TEXT, R, Patterns::default());
        secret_inside.is_password = true;
        assert_eq!(press(&[secret_inside, hit(BUTTON, R, invoke())], AT), None);
    }

    fn field(current: &str) -> FocusField {
        FocusField {
            control_type: EDIT,
            is_password: false,
            has_value: true,
            read_only: false,
            current: Some(current.into()),
            has_text: true,
            caret_at_end: true,
        }
    }

    #[test]
    fn a_selection_or_a_caret_elsewhere_is_typed_for_real() {
        // SOL-7: Heffy typed 100, the person selected it and asked for 20:
        // setting "10020" is not what typing 20 over the selection does.
        let mut f = field("100");
        f.caret_at_end = false;
        assert_eq!(type_text(&f, "20", Some("100")), None);
        let mut empty = field("");
        empty.caret_at_end = false;
        assert_eq!(type_text(&empty, "x", None), None);
        assert_eq!(type_text(&field("100"), "20", Some("100")), Some(UiaAct::SetValue("10020".into())));
    }

    #[test]
    fn what_was_set_stops_standing_after_the_person_types_or_the_hooks_are_lost() {
        assert!(last_set_stands(5, 5));
        assert!(!last_set_stands(5, 6), "a key since");
        assert!(!last_set_stands(u64::MAX, u64::MAX), "hooks lost");
        assert!(!last_set_stands(5, u64::MAX));
    }

    #[test]
    fn a_field_whose_caret_cannot_be_placed_is_typed_for_real() {
        // Review 3: SetValue leaves the caret at the start in WinForms, WPF
        // and Edit; without a text pattern it cannot be put at the end.
        let mut f = field("");
        f.has_text = false;
        assert_eq!(type_text(&f, "Amount: ", None), None);
    }

    /// Hands that answer what a test says and record what they were asked.
    struct FakeHands {
        answer: Attempt,
        asked: Vec<String>,
        forgot: u32,
    }
    impl Hands for FakeHands {
        fn press(&mut self, x: f64, y: f64, _t: Option<TargetBinding>, _g: Guard) -> Attempt {
            self.asked.push(format!("press {x} {y}"));
            self.answer.clone()
        }
        fn type_text(&mut self, text: &str, _t: Option<TargetBinding>, _g: Guard) -> Attempt {
            self.asked.push(format!("type {text}"));
            self.answer.clone()
        }
        fn forget(&mut self) {
            self.forgot += 1;
        }
    }
    fn hands(answer: Attempt) -> FakeHands {
        FakeHands {
            answer,
            asked: Vec::new(),
            forgot: 0,
        }
    }
    fn fine() -> Result<(), String> {
        Ok(())
    }
    fn click() -> Vec<PlannedEvent> {
        use freefall_client_core::lines::Button;
        vec![
            PlannedEvent::MouseMove { x: 140.0, y: 115.0 },
            PlannedEvent::MouseDown { button: Button::Left },
            PlannedEvent::MouseUp { button: Button::Left },
        ]
    }

    #[test]
    fn a_pattern_that_failed_is_never_repeated_with_real_input() {
        // Review 1: Invoke timed out but the slow handler sent the mail.
        let mut h = hands(Attempt::Uncertain("Invoke timed out".into()));
        let next = step(&mut h, &click(), None, true, false, &fine);
        let Next::Stop(e) = next else { panic!("{next:?}") };
        assert!(e.starts_with("ax_uncertain: Invoke timed out"), "{e}");
        assert_eq!(h.asked, ["press 140 115"]);
        let mut h = hands(Attempt::Uncertain("SetValue timed out".into()));
        let typed = [PlannedEvent::Unicode { text: "100".into() }];
        assert!(matches!(step(&mut h, &typed, None, true, false, &fine), Next::Stop(e) if e.starts_with("ax_uncertain")));
    }

    #[test]
    fn a_promised_step_that_can_no_longer_be_done_without_the_pointer_stops() {
        // Review 4: the person's moves were let pass because of the promise.
        let mut h = hands(Attempt::Skip);
        assert!(matches!(step(&mut h, &click(), None, true, true, &fine), Next::Stop(e) if e.starts_with("not_hands_off")));
        // Something held: the hands are not even asked, and still no real click.
        let mut h = hands(Attempt::Done("ax-press"));
        assert!(matches!(step(&mut h, &click(), None, false, true, &fine), Next::Stop(_)));
        assert!(h.asked.is_empty());
    }

    #[test]
    fn real_input_only_when_nothing_was_called_and_nothing_promised() {
        let mut h = hands(Attempt::Skip);
        assert_eq!(step(&mut h, &click(), None, true, false, &fine), Next::Real);
        assert_eq!(h.forgot, 1);
        let mut h = hands(Attempt::Done("ax-press"));
        assert_eq!(step(&mut h, &click(), None, true, false, &fine), Next::Done("ax-press"));
        // A double click or a drag is never for the hands.
        let mut h = hands(Attempt::Done("ax-press"));
        let mut two = click();
        two.extend(click());
        assert_eq!(step(&mut h, &two, None, true, false, &fine), Next::Real);
        assert!(h.asked.is_empty());
    }

    fn id(rt: &[i32], rect: [i32; 4], pid: u32) -> ElementId {
        ElementId { runtime_id: rt.to_vec(), rect, pid }
    }

    #[test]
    fn what_was_judged_binds_what_is_acted_on_by_runtime_id_rectangle_and_process() {
        // G2-4: "Archive" judged at the point, "Delete" there when pressed.
        let archive = id(&[42, 7, 1], [100, 100, 80, 30], 500);
        assert_eq!(bind(Some(&archive), &archive.clone()), Bind::Same);
        let delete = id(&[42, 7, 2], [100, 100, 80, 30], 500);
        assert!(matches!(bind(Some(&archive), &delete), Bind::Differs(_)));
        // Any one of the three is enough to refuse.
        assert!(matches!(bind(Some(&archive), &id(&[42, 7, 1], [100, 100, 80, 31], 500)), Bind::Differs(_)));
        assert!(matches!(bind(Some(&archive), &id(&[42, 7, 1], [100, 100, 80, 30], 501)), Bind::Differs(_)));
        // Nothing judged at the point: nothing to bind (no hands-off press).
        assert_eq!(bind(None, &archive), Bind::Unjudged);
        // An element with no runtime id cannot be told from another.
        let blind = id(&[], [100, 100, 80, 30], 500);
        assert!(matches!(bind(Some(&blind), &blind.clone()), Bind::Differs(_)));
        assert!(matches!(bind(Some(&archive), &blind), Bind::Differs(_)));
    }

    #[test]
    fn typing_by_value_refuses_before_the_value_when_the_field_is_not_the_one_judged() {
        // G2-4: the focus moved, or the field's text changed, while the field was read.
        struct Moved(Vec<&'static str>);
        impl TypeOps for Moved {
            fn pattern(&mut self) -> bool {
                true
            }
            fn still_there(&mut self) -> Result<(), String> {
                self.0.push("still_there");
                Err("off_target_element: the text of the field changed meanwhile".into())
            }
            fn set_value(&mut self) -> Result<(), String> {
                self.0.push("set");
                Ok(())
            }
            fn caret_to_end(&mut self, _g: Guard) -> Result<bool, String> {
                self.0.push("caret");
                Ok(true)
            }
        }
        let mut ops = Moved(Vec::new());
        let a = type_sequence(&mut ops, &fine);
        assert!(matches!(&a, Attempt::Refused(e) if e.starts_with("off_target_element")), "{a:?}");
        assert_eq!(ops.0, ["still_there"], "nothing was set");
    }

    #[test]
    fn the_judged_points_are_remembered_by_point_and_the_oldest_goes_first() {
        let mut j = Judged::default();
        for i in 0..10 {
            j.note_point((i * 10, i * 10), id(&[i], [0, 0, 1, 1], 1));
        }
        assert!(j.point((0, 0)).is_none() && j.point((10, 10)).is_none(), "only the newest {JUDGED_POINTS}");
        assert_eq!(j.point((90, 90)).unwrap().runtime_id, [9]);
        // The same point again replaces what was there.
        j.note_point((90, 90), id(&[99], [0, 0, 1, 1], 1));
        assert_eq!(j.point((90, 90)).unwrap().runtime_id, [99]);
        // The point ax.at read and the planned click may differ by one pixel.
        assert_eq!(j.point((91, 89)).unwrap().runtime_id, [99]);
        assert!(j.point((92, 90)).is_none(), "two pixels away is another point");
        assert!(j.focus().is_none());
        j.note_focus(Some(id(&[5], [0, 0, 1, 1], 1)));
        assert_eq!(j.focus().unwrap().runtime_id, [5]);
    }

    #[test]
    fn a_control_that_moved_or_went_off_while_focus_was_set_is_not_pressed() {
        // G5: the point must still be inside an enabled, non-password control.
        assert!(still_pressable(true, false, R, AT));
        assert!(!still_pressable(false, false, R, AT), "disabled meanwhile");
        assert!(!still_pressable(true, true, R, AT), "a password field now");
        assert!(!still_pressable(true, false, [300.0, 300.0, 80.0, 30.0], AT), "moved away from the point");
    }

    #[test]
    fn typing_the_request_in_the_panel_keeps_the_window_it_is_about() {
        // Review 9: the panel comes to the front when the request is typed.
        let mut last = None;
        assert_eq!(front_of(Some(10), false, &mut last, None, |_| true), Some(10));
        assert_eq!(front_of(Some(99), true, &mut last, None, |_| true), Some(10));
        // Closed meanwhile: nothing.
        assert_eq!(front_of(Some(99), true, &mut last, None, |_| false), None);
        // Another app in front: that one.
        assert_eq!(front_of(Some(20), false, &mut last, None, |_| true), Some(20));
        assert_eq!(front_of(None, false, &mut last, None, |_| true), None);
        // The panel first, before any other window: nothing.
        assert_eq!(front_of(Some(99), true, &mut None, None, |_| true), None);
    }

    #[test]
    fn a_window_that_was_in_front_between_two_polls_is_the_one_the_panel_request_is_about() {
        // SOL2-8: A is read, the person switches to B and opens the panel
        // before the next poll: only the foreground event knows B.
        let mut last = None;
        assert_eq!(front_of(Some(10), false, &mut last, None, |_| true), Some(10));
        assert_eq!(front_of(Some(99), true, &mut last, Some(20), |_| true), Some(20));
        // B closed before the request is read: nothing, never A.
        assert_eq!(front_of(Some(99), true, &mut last, Some(20), |w| w != 20), None);
    }

    #[test]
    fn controls_inside_a_document_are_marked_as_content() {
        let el = |t: i32, name: &str| Listed {
            control_type: t,
            name: name.into(),
            rect: [0.0, 0.0, 50.0, 20.0],
            is_enabled: true,
            process_id: 7,
            ..Default::default()
        };
        let mut doc = el(DOCUMENT, "Inbox - Mail");
        doc.children = vec![el(HYPERLINK, "Unsubscribe")];
        let mut root = el(WINDOW, "Mail");
        root.children = vec![el(BUTTON, "Reply"), doc];
        let got: Vec<(String, bool)> = list(&root, &[7]).into_iter().map(|c| (c.name, c.content)).collect();
        assert_eq!(got, [("Reply".to_string(), false), ("Unsubscribe".into(), true)]);
    }

    #[test]
    fn typing_sets_the_value_only_where_that_equals_typing() {
        assert_eq!(type_text(&field(""), "hello", None), Some(UiaAct::SetValue("hello".into())));
        // Typing goes on where this client left it.
        assert_eq!(type_text(&field("hello"), " world", Some("hello")), Some(UiaAct::SetValue("hello world".into())));
        // Text it did not set: the caret could be anywhere, type for real.
        assert_eq!(type_text(&field("draft"), "x", None), None);
        assert_eq!(type_text(&field("draft"), "x", Some("other")), None);
        // A Return submits, a Tab moves on: setting a value does neither.
        assert_eq!(type_text(&field(""), "hi\n", None), None);
        assert_eq!(type_text(&field(""), "a\tb", None), None);
        assert_eq!(type_text(&field(""), "a\u{2028}b", None), None);
        assert_eq!(type_text(&field(""), "", None), None);
        assert_eq!(type_text(&field(""), &"a".repeat(MAX_SET_CHARS + 1), None), None);
    }

    #[test]
    fn password_read_only_and_non_fields_are_typed_for_real() {
        let mut pw = field("");
        pw.is_password = true;
        assert_eq!(type_text(&pw, "secret", None), None);
        let mut ro = field("");
        ro.read_only = true;
        assert_eq!(type_text(&ro, "x", None), None);
        let mut doc = field("");
        doc.control_type = DOCUMENT; // a page or a rich editor: keys
        assert_eq!(type_text(&doc, "x", None), None);
        let mut no_value = field("");
        no_value.has_value = false;
        assert_eq!(type_text(&no_value, "x", None), None);
        let mut unread = field("");
        unread.current = None;
        assert_eq!(type_text(&unread, "x", None), None);
    }

    #[test]
    fn the_controls_list_leaves_out_secrets_other_processes_and_hidden_parts() {
        let el = |t: i32, name: &str, pid: u32| Listed {
            control_type: t,
            name: name.into(),
            rect: [0.0, 0.0, 50.0, 20.0],
            is_enabled: true,
            process_id: pid,
            ..Default::default()
        };
        let mut pw = el(EDIT, "Password", 7);
        pw.is_password = true;
        pw.children = vec![el(BUTTON, "Show password", 7)];
        let mut hidden = el(50033, "Hidden pane", 7);
        hidden.is_offscreen = true;
        hidden.children = vec![el(BUTTON, "Hidden button", 7)];
        let mut other = el(50033, "Embedded", 9);
        other.children = vec![el(BUTTON, "Other app's button", 9)];
        let mut root = el(WINDOW, "Sign in", 7);
        root.children = vec![
            el(BUTTON, "Sign in", 7),
            el(EDIT, "User name", 7),
            pw,
            hidden,
            other,
            el(TEXT, "Welcome back", 7),
            el(BUTTON, "", 7),
            el(HYPERLINK, "Forgot  password?\n", 7),
        ];
        let got: Vec<(String, String)> = list(&root, &[7]).into_iter().map(|c| (c.role, c.name)).collect();
        assert_eq!(
            got,
            [
                ("button".to_string(), "Sign in".to_string()),
                ("field".into(), "User name".into()),
                ("link".into(), "Forgot password?".into())
            ]
        );
        assert_eq!(list(&root, &[7, 9]).len(), 4, "a Store app's content process is listed too");
    }

    // ----- SOL-2: the checks of real input are made again, late

    use std::cell::Cell;

    /// A guard that passes `ok` times and then refuses with `why`.
    fn guard_ok_for(ok: u32, why: &'static str) -> (impl Fn() -> Result<(), String>, Rc<Cell<u32>>) {
        let calls = Rc::new(Cell::new(0));
        let seen = calls.clone();
        let g = move || {
            calls.set(calls.get() + 1);
            if calls.get() > ok { Err(why.to_string()) } else { Ok(()) }
        };
        (g, seen)
    }

    #[test]
    fn real_input_after_the_slow_reads_is_checked_again_and_refused_when_the_person_moved_on() {
        // The reads came to Skip, but meanwhile another app came to the front:
        // the first typed character of a secret must not go there.
        let mut h = hands(Attempt::Skip);
        let (guard, calls) = guard_ok_for(0, "off_target_window");
        let typed = [PlannedEvent::Unicode { text: "secret".into() }];
        assert_eq!(step(&mut h, &typed, None, true, false, &guard), Next::Stop("off_target_window".into()));
        assert_eq!(calls.get(), 1);
        // Nothing to ask the hands (a key press, a drag, something held): real input is still checked.
        let mut h = hands(Attempt::Done("ax-press"));
        let (guard, _) = guard_ok_for(0, "bad_command: release Shift, Ctrl, Alt and Win before Heffy types");
        assert!(matches!(step(&mut h, &click(), None, false, false, &guard), Next::Stop(e) if e.starts_with("bad_command")));
        // Every check still holds: real input as before.
        let (guard, _) = guard_ok_for(1, "never");
        assert_eq!(step(&mut hands(Attempt::Skip), &click(), None, true, false, &guard), Next::Real);
    }

    #[derive(Default)]
    struct Press {
        calls: Vec<&'static str>,
        landed: bool,
        has_pattern: bool,
        fails: bool,
    }
    impl PressOps for Press {
        fn focus(&mut self) -> Result<bool, String> {
            self.calls.push("focus");
            Ok(self.landed)
        }
        fn pattern(&mut self) -> bool {
            self.calls.push("pattern");
            self.has_pattern
        }
        fn call(&mut self) -> Result<(), String> {
            self.calls.push("call");
            if self.fails { Err("Invoke failed".into()) } else { Ok(()) }
        }
    }
    fn press_ops() -> Press {
        Press { landed: true, has_pattern: true, ..Default::default() }
    }

    #[test]
    fn a_press_checks_before_the_focus_moves_and_again_before_the_press() {
        // Changed before anything was touched: refused, no call made.
        let mut ops = press_ops();
        let (g, _) = guard_ok_for(0, "off_target_window");
        assert_eq!(press_sequence(&mut ops, true, &g), Attempt::Refused("off_target_window".into()));
        assert!(ops.calls.is_empty());
        // The focus moved, then the person changed window: it acted, so uncertain, never a clean skip.
        let mut ops = press_ops();
        let (g, _) = guard_ok_for(1, "off_target_window");
        let a = press_sequence(&mut ops, true, &g);
        assert!(matches!(&a, Attempt::Uncertain(e) if e.contains("off_target_window") && e.contains("focus")), "{a:?}");
        assert_eq!(ops.calls, ["focus", "pattern"], "no press");
        // A control a click does not focus: nothing acted yet, so a clean refusal.
        let mut ops = press_ops();
        let (g, _) = guard_ok_for(1, "off_target_window");
        assert_eq!(press_sequence(&mut ops, false, &g), Attempt::Refused("off_target_window".into()));
        assert_eq!(ops.calls, ["pattern"]);
        // Everything holds: focused, pattern, press.
        let mut ops = press_ops();
        let (g, calls) = guard_ok_for(2, "never");
        assert_eq!(press_sequence(&mut ops, true, &g), Attempt::Done("ax-press"));
        assert_eq!(ops.calls, ["focus", "pattern", "call"]);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn after_the_focus_was_set_nothing_is_not_yet_acted() {
        // The focus did not land (a slow SetFocus may land late), or the pattern
        // is gone: a real click after that would be a second action.
        let mut ops = Press { landed: false, has_pattern: true, ..Default::default() };
        assert!(matches!(press_sequence(&mut ops, true, &fine), Attempt::Uncertain(_)));
        let mut ops = Press { landed: true, has_pattern: false, ..Default::default() };
        assert!(matches!(press_sequence(&mut ops, true, &fine), Attempt::Uncertain(_)));
        // Before any focus move: a missing pattern is a clean skip, as before.
        let mut ops = Press { landed: true, has_pattern: false, ..Default::default() };
        assert_eq!(press_sequence(&mut ops, false, &fine), Attempt::Skip);
        let mut ops = Press { landed: true, has_pattern: true, fails: true, ..Default::default() };
        assert!(matches!(press_sequence(&mut ops, true, &fine), Attempt::Uncertain(e) if e == "Invoke failed"));
    }

    #[derive(Default)]
    struct Typing {
        calls: Vec<&'static str>,
        has_pattern: bool,
        caret: bool,
    }
    impl TypeOps for Typing {
        fn pattern(&mut self) -> bool {
            self.calls.push("pattern");
            self.has_pattern
        }
        fn set_value(&mut self) -> Result<(), String> {
            self.calls.push("set");
            Ok(())
        }
        fn caret_to_end(&mut self, _guard: Guard) -> Result<bool, String> {
            self.calls.push("caret");
            Ok(self.caret)
        }
    }

    #[test]
    fn typing_by_value_checks_before_the_value_and_before_the_caret() {
        let mut ops = Typing { has_pattern: true, caret: true, ..Default::default() };
        let (g, _) = guard_ok_for(1, "off_target_window");
        assert_eq!(type_sequence(&mut ops, &g), Attempt::Refused("off_target_window".into()));
        assert_eq!(ops.calls, ["pattern"], "the value was not set");
        // The value is set, then the window changes: it acted.
        let mut ops = Typing { has_pattern: true, caret: true, ..Default::default() };
        let (g, _) = guard_ok_for(2, "off_target_window");
        assert!(matches!(type_sequence(&mut ops, &g), Attempt::Uncertain(e) if e.contains("value was set")));
        assert_eq!(ops.calls, ["pattern", "set"]);
        let mut ops = Typing { has_pattern: true, caret: true, ..Default::default() };
        assert_eq!(type_sequence(&mut ops, &fine), Attempt::Done("ax-value"));
        let mut ops = Typing { has_pattern: true, caret: false, ..Default::default() };
        assert!(matches!(type_sequence(&mut ops, &fine), Attempt::Uncertain(_)));
        let mut ops = Typing::default();
        assert_eq!(type_sequence(&mut ops, &fine), Attempt::Skip);
    }

    // ----- SOL-6: a key or Stop during the slow calls stops the step

    #[test]
    fn a_key_pressed_during_a_slow_set_focus_stops_the_press() {
        let count = Cell::new(0u64);
        let now = Cell::new(std::time::Instant::now());
        let (user_input, clock) = (|| count.get(), || now.get());
        let budget = Budget::new(&user_input, &clock);
        let guard = || budget.check();
        // SetFocus is slow, and the person presses Esc twice while it runs.
        struct Slow<'a>(&'a Cell<u64>, Vec<&'static str>);
        impl PressOps for Slow<'_> {
            fn focus(&mut self) -> Result<bool, String> {
                self.1.push("focus");
                self.0.set(self.0.get() + 2);
                Ok(true)
            }
            fn pattern(&mut self) -> bool {
                self.1.push("pattern");
                true
            }
            fn call(&mut self) -> Result<(), String> {
                self.1.push("call");
                Ok(())
            }
        }
        let mut ops = Slow(&count, Vec::new());
        let a = press_sequence(&mut ops, true, &guard);
        assert!(matches!(&a, Attempt::Uncertain(e) if e.contains("user input")), "{a:?}");
        assert!(!ops.1.contains(&"call"), "Invoke never ran: {:?}", ops.1);
    }

    #[test]
    fn the_whole_step_has_one_time_cap_and_lost_hooks_stop_it() {
        let count = Cell::new(0u64);
        let now = Cell::new(std::time::Instant::now());
        let (user_input, clock) = (|| count.get(), || now.get());
        let budget = Budget::new(&user_input, &clock);
        assert_eq!(budget.check(), Ok(()));
        now.set(now.get() + std::time::Duration::from_millis(STEP_MS + 1));
        assert!(budget.check().unwrap_err().starts_with("slow_app"));
        // Typing by value: the caret move after a slow SetValue is checked too.
        let budget = Budget::new(&user_input, &clock);
        let mut ops = Typing { has_pattern: true, caret: true, ..Default::default() };
        let guard = || {
            let r = budget.check();
            now.set(now.get() + std::time::Duration::from_millis(1500));
            r
        };
        let a = type_sequence(&mut ops, &guard);
        assert!(matches!(a, Attempt::Uncertain(e) if e.starts_with("slow_app")));
        assert!(!ops.calls.contains(&"caret"));
        count.set(u64::MAX);
        assert!(Budget::new(&user_input, &clock).check().is_err(), "lost hooks");
    }

    // ----- SOL2-6: the person selects text while the caret is being prepared

    #[test]
    fn text_the_person_selects_after_the_value_is_set_is_not_unselected() {
        let count = Cell::new(0u64);
        let now = Cell::new(std::time::Instant::now());
        let (user_input, clock) = (|| count.get(), || now.get());
        let budget = Budget::new(&user_input, &clock);
        let guard = || budget.check();
        // The reads before `Select` take a while; the person drags a
        // selection across the field meanwhile.
        struct Prep<'a>(&'a Cell<u64>, Vec<&'static str>);
        impl TypeOps for Prep<'_> {
            fn pattern(&mut self) -> bool {
                true
            }
            fn set_value(&mut self) -> Result<(), String> {
                Ok(())
            }
            fn caret_to_end(&mut self, guard: Guard) -> Result<bool, String> {
                self.0.set(self.0.get() + 1);
                guard()?;
                self.1.push("select");
                Ok(true)
            }
        }
        let mut ops = Prep(&count, Vec::new());
        let a = type_sequence(&mut ops, &guard);
        assert!(matches!(&a, Attempt::Uncertain(e) if e.contains("user input")), "{a:?}");
        assert!(ops.1.is_empty(), "the person's selection was replaced: {:?}", ops.1);
    }

    #[test]
    fn each_call_of_a_step_is_capped_by_what_is_left_of_it() {
        let ms = std::time::Duration::from_millis;
        assert_eq!(call_cap_ms(1000, ms(2500)), 1000);
        assert_eq!(call_cap_ms(1000, ms(300)), 300);
        assert_eq!(call_cap_ms(1000, ms(0)), 1, "no time left is still a cap, not 0 = no cap");
        let count = Cell::new(0u64);
        let now = Cell::new(std::time::Instant::now());
        let (user_input, clock) = (|| count.get(), || now.get());
        let budget = Budget::new(&user_input, &clock);
        let left = budget.deadline().saturating_duration_since(now.get());
        assert_eq!(left, ms(STEP_MS));
        now.set(now.get() + ms(2000));
        assert_eq!(call_cap_ms(1000, budget.deadline().saturating_duration_since(now.get())), 500);
    }
}
