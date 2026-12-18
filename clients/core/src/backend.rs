//! The OS seams. Each client implements these for its platform; `fakes`
//! implements them for tests on any OS.

use crate::controls::ActiveControls;
use crate::open::{self, OpenOutcome, OpenRequest};
use crate::plan::PlannedEvent;
use crate::privacy::{AxNode, CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use crate::protocol::{AxElement, DisplayInfo, Mode};

/// One encoded frame.
#[derive(Debug, Clone)]
pub struct Frame {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The process the pixels came from: Some(binding) for a Private-mode
    /// frame built only from that process's windows, None for full screen.
    pub owner: Option<TargetBinding>,
}

/// A command result error: an action through UI Automation was called and
/// did not answer cleanly (a timeout, a provider error), so it may or may
/// not have acted. Never repeated with real input; the brain looks again.
pub const AX_UNCERTAIN: &str = "ax_uncertain";
/// A command result error: the batch was promised to run without the
/// person's pointer (their mouse moves were let pass), and when it ran
/// UI Automation could no longer do it. Never done with the real pointer.
pub const NOT_HANDS_OFF: &str = "not_hands_off";
/// A command result error: a mouse button press or release with no point of
/// its own (`hold mouse`, `release mouse`) came after a step that went
/// through UI Automation, which leaves the person's pointer where it was. The
/// brain judged the control the click went to, not what is under their
/// pointer, so nothing is pressed; a `move X Y` first puts the pointer there.
pub const POINTER_NOT_THERE: &str = "pointer_not_there";

pub trait Capture {
    /// Re-read the display layout before bounds are used for a frame
    /// (#748). Default: no-op for backends that already read live
    /// coordinates (X11) or cannot change (portal snapshots). The session
    /// calls this at the top of every capture cycle.
    fn refresh(&mut self) {}
    fn displays(&self) -> Vec<DisplayInfo>;
    /// `[x, y, w, h]` of a display in global points.
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]>;
    /// Full screen only: the display to capture this cycle, read after
    /// `refresh` (Windows: the monitor under the pointer, so capture follows
    /// the user between monitors). None, the default, keeps the session's
    /// display. Private mode never asks.
    fn active_display(&self) -> Option<u32> {
        None
    }
    /// Top-level windows with their owning process (for Private mode).
    fn windows(&self) -> Vec<WindowInfo>;
    /// Capture what `plan` allows: its region, masked to `plan.keep` when set.
    /// Windows: Windows.Graphics.Capture (per window in Private mode).
    /// Linux: X11 per-window capture, or the ScreenCast portal on Wayland.
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String>;
    /// A line for the local log about the last grab, when there is news
    /// (Windows: which windows the password scan blacked out).
    fn take_note(&mut self) -> Option<String> {
        None
    }
    /// The pointer in global points, for `client.state` when no UI reports
    /// it. None (the default): the session sends no state of its own.
    fn pointer(&self) -> Option<[f64; 2]> {
        None
    }
    /// The app instance in front (the owner of the foreground window), for
    /// `client.state.frontmost_app` when no UI reports it. Only the target's
    /// name is ever sent (`privacy::frontmost_for_wire`).
    fn frontmost(&self) -> Option<TargetBinding> {
        None
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AxAction {
    Press,
    Focus,
    Insert(String),
}

/// The element with keyboard focus, for `client.state.ax_focus`: what Space
/// or Return would press. Never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Focused {
    /// The role as the element table names it ("field", "button"), or
    /// [`SECURE_ROLE`] for a password field.
    pub role: String,
    /// Its name (name, help text, else its nearest named ancestor), at most
    /// [`FOCUS_NAME_CHARS`] characters; "" when it has none.
    pub title: String,
    /// The title and text of the dialog around it.
    pub context: Option<String>,
    /// The file name of the program it belongs to (`WindowsTerminal.exe`),
    /// at most [`FOCUS_PROGRAM_CHARS`] characters, never a path; None when
    /// the backend cannot tell.
    pub program: Option<String>,
    /// `Some("ancestor")` when `title` is a named ancestor's, not the
    /// element's own name: the brain then does not know what a click there
    /// presses (S12). None when the name is its own or empty.
    pub named_by: Option<&'static str>,
    /// True when part of the dialog's text is missing from `context`: more
    /// text nodes than were read, or a text longer than what is sent. The
    /// brain then cannot tell what the dialog warns about.
    pub context_cut: bool,
}

/// The role a focused password field is reported with: its name is sent,
/// its value never.
pub const SECURE_ROLE: &str = "securefield";
/// The longest focus name sent (as on macOS).
pub const FOCUS_NAME_CHARS: usize = 120;
/// The longest dialog context sent.
pub const FOCUS_CONTEXT_CHARS: usize = 300;
/// The longest program file name sent.
pub const FOCUS_PROGRAM_CHARS: usize = 64;

pub trait Accessibility {
    /// The bound target's accessibility tree, rects in pixels of the frame
    /// that shows `region` at `frame` size. Reads only that process.
    /// Windows: UI Automation. Linux: AT-SPI.
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String>;
    /// Act on an element without the pointer (invoke, focus, set value).
    /// Returns the `observed.via` value: ax-press, ax-focus, ax-insert, ax-value.
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String>;
    /// The focused element of `target` (Private mode), or of the app in
    /// front without one. None when another app has focus while a target is
    /// bound (its element never leaves the client), when nothing has focus,
    /// or when the backend cannot tell (the default).
    fn focused(&mut self, target: Option<TargetBinding>) -> Option<Focused> {
        let _ = target;
        None
    }
    /// The control under global point `at`, reported like [`focused`]
    /// (role, name else its nearest named ancestor, the dialog around it,
    /// the program), never a value (S12). None on one of Freefall's own
    /// windows, on another app than `target` when one is bound, on nothing,
    /// or when the backend cannot tell (the default).
    ///
    /// [`focused`]: Accessibility::focused
    fn at(&mut self, at: [f64; 2], target: Option<TargetBinding>) -> Option<Focused> {
        let _ = (at, target);
        None
    }
    /// Whether [`at`](Accessibility::at) can answer: the client then sends
    /// the `ax.at` capability.
    fn names_points(&self) -> bool {
        false
    }
    /// The controls of the window in front, rects in global points, for the
    /// local target check and the numbers (`ax.find`). Names, roles, places
    /// and whether each is enabled; never a value, never a password field
    /// or anything under one, never one of the client's own windows
    /// (`Err(OWN_WINDOW)`); with a `target`, only its window (another app in
    /// front is `Err(OFF_TARGET)`). A read takes a bounded time: a slow app
    /// is `Err(SLOW_APP)`. Unsupported by default.
    fn controls(&mut self, target: Option<TargetBinding>) -> Result<ActiveControls, String> {
        let _ = target;
        Err(crate::controls::UNSUPPORTED.into())
    }
    /// The window in front, as [`ActiveControls::window`] names it; None
    /// for one of the client's own windows or when the backend cannot tell.
    fn front_window(&mut self) -> Option<u64> {
        None
    }
    /// The next [`controls`](Accessibility::controls) reads the window
    /// again instead of reusing a recent read (a picked number is checked
    /// against the window as it is now).
    fn forget_controls(&mut self) {}
    /// Whether [`controls`](Accessibility::controls) works: the client then
    /// sends the `ax.find` capability.
    fn lists_controls(&self) -> bool {
        false
    }
}

pub trait Input {
    /// `input_backend` in session.create.
    fn name(&self) -> &'static str;
    /// Post events. Background mode delivers to `target` only (no pointer
    /// takeover); drive mode posts system input. Returns `observed.via`.
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String>;
    /// Keys and buttons the agent holds down now (`plan::Held::names`). A
    /// backend that posts system input tracks them, leaves them out of its
    /// "user holds a modifier" check, and lets go of them in `release_all`.
    fn held(&self) -> Vec<String> {
        Vec::new()
    }
    /// Let go of everything the agent holds; returns what was released. The
    /// session calls it on Esc twice, user takeover, a failed post, `release
    /// all` and exit. A backend whose post fails part way through also
    /// releases before returning the error.
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    /// Let go as a stop does (Esc twice, takeover, a failed post, exit): a
    /// held mouse button first goes back to where it went down
    /// (`Held::let_go_events`), so the control it was dragged onto does not
    /// fire. Backends that hold a button override it.
    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_all()
    }
    /// Drive mode: would this batch act without the person's pointer (a
    /// single left click that UI Automation presses on the control under
    /// it, typing that sets the value of the focused field)? The session
    /// then lets the person's mouse moves pass while it runs; a key, a
    /// button press or a scroll still takes over. False by default.
    fn hands_off(&mut self, events: &[PlannedEvent], mode: Mode, target: Option<TargetBinding>) -> bool {
        let _ = (events, mode, target);
        false
    }
    /// Set before [`post`](Input::post) when [`hands_off`](Input::hands_off)
    /// promised this batch would not use the pointer (the session may have
    /// let the person's mouse moves pass because of it): the backend then
    /// never falls back to real input and fails with `not_hands_off` when it
    /// can no longer act without the pointer. Cleared after the post.
    fn require_hands_off(&mut self, on: bool) {
        let _ = on;
    }
    /// Where the person's pointer really is now, in global points (None:
    /// unknown). The session reads it right before a button press or release
    /// that has no point of its own, and presses only where the last step
    /// that moved the pointer put it.
    fn pointer_position(&self) -> Option<[f64; 2]> {
        None
    }
    /// Whether this backend can read the real pointer at all. One that
    /// cannot (the default) is never refused a press for not matching it.
    fn reads_pointer(&self) -> bool {
        false
    }
    /// Whether [`Input::open`] works: the session then advertises the
    /// `open` capability and the brain plans `open "Name"` lines.
    fn can_open(&self) -> bool {
        false
    }
    /// `open "..."`: posts no input events. Dry-run only resolves the name;
    /// Background never brings anything forward; Drive brings what it
    /// opened forward. With a target, only that app (or a web link in it,
    /// when it is a browser) is opened: anything else is `off_target_app`.
    /// Errors: `open_not_found`, `off_target_app`, `open_failed: ...`.
    fn open(&mut self, req: &OpenRequest) -> Result<OpenOutcome, String> {
        let _ = req;
        Err(open::UNSUPPORTED.into())
    }
}

/// Every OS seam a client needs, boxed so the session is OS-neutral.
pub struct Backends {
    pub capture: Box<dyn Capture>,
    pub ax: Box<dyn Accessibility>,
    pub input: Box<dyn Input>,
    pub probe: Box<dyn ProcessProbe>,
}
