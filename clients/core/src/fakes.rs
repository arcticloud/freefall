//! Fake OS backends: a fixture frame, a scripted accessibility tree, an input
//! recorder. They run on any OS and never touch the real screen, pointer or
//! keyboard, so the whole client is testable on a Mac.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::backend::{Accessibility, AxAction, Backends, Capture, Focused, Frame, Input};
use crate::controls::ActiveControls;
use crate::open::{OpenOutcome, OpenRequest};
use crate::plan::{Held, PlannedEvent};
use crate::privacy::{AxNode, CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use crate::protocol::{AxElement, DisplayInfo, Mode};

/// 1280x800 JPEG: white, a blue button-sized block in the middle.
pub const FIXTURE_JPEG: &[u8] = include_bytes!("../fixtures/frame.jpg");
pub const FIXTURE_SIZE: [u32; 2] = [1280, 800];

pub struct FakeCapture {
    pub display: DisplayInfo,
    pub windows: Vec<WindowInfo>,
    /// The owner the next frames report (Private mode). None = full screen.
    pub owner: Option<TargetBinding>,
    pub grabs: Rc<RefCell<u32>>,
    pub pointer: Rc<RefCell<Option<[f64; 2]>>>,
}

impl FakeCapture {
    pub fn new() -> Self {
        FakeCapture {
            display: DisplayInfo {
                id: 1,
                width_pt: 1280.0,
                height_pt: 800.0,
                scale: 1.0,
                origin: [0.0, 0.0],
            },
            windows: Vec::new(),
            owner: None,
            grabs: Rc::new(RefCell::new(0)),
            pointer: Rc::new(RefCell::new(None)),
        }
    }
}

impl Default for FakeCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl Capture for FakeCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        vec![self.display.clone()]
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        (display == self.display.id).then_some([
            self.display.origin[0],
            self.display.origin[1],
            self.display.width_pt,
            self.display.height_pt,
        ])
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.windows.clone()
    }
    fn pointer(&self) -> Option<[f64; 2]> {
        *self.pointer.borrow()
    }
    fn frontmost(&self) -> Option<TargetBinding> {
        self.owner
    }
    fn grab(&mut self, _display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        *self.grabs.borrow_mut() += 1;
        // The fixture stands in for whatever the plan allows; Private-mode
        // frames report the owner the test set.
        let owner = if plan.keep.is_some() { self.owner } else { None };
        Ok(Frame {
            jpeg: FIXTURE_JPEG.to_vec(),
            width: FIXTURE_SIZE[0],
            height: FIXTURE_SIZE[1],
            owner,
        })
    }
}

#[derive(Default)]
pub struct FakeAccessibility {
    pub tree: Rc<RefCell<Vec<AxNode>>>,
    pub acted: Rc<RefCell<Vec<(String, AxAction)>>>,
    pub reads: Rc<RefCell<Vec<TargetBinding>>>,
    /// What `focused` answers, and every target it was asked about.
    pub focus: Rc<RefCell<Option<Focused>>>,
    pub focus_reads: Rc<RefCell<Vec<Option<TargetBinding>>>>,
    /// What `at` answers, every point it was asked about, and whether it
    /// can answer at all (the `ax.at` capability; off by default).
    pub under: Rc<RefCell<Option<Focused>>>,
    pub under_reads: PointReads,
    pub points: Rc<RefCell<bool>>,
    /// What `controls` answers (None: unsupported, no `ax.find`), every
    /// target it was asked for, and what `front_window` answers.
    pub controls: Rc<RefCell<Option<Result<ActiveControls, String>>>>,
    pub control_reads: Rc<RefCell<Vec<Option<TargetBinding>>>>,
    pub front: Rc<RefCell<Option<u64>>>,
    /// How many times a fresh controls read was asked for.
    pub control_forgets: Rc<RefCell<u32>>,
    /// The window truly in front, as (window, is it Heffy's own), like the
    /// Windows backend sees it: while it is Heffy's own the backend answers
    /// the last other window it saw in front, and has none before it saw one.
    /// None: `front` is the answer.
    pub raw_front: Rc<RefCell<Option<(u64, bool)>>>,
    /// The other windows the system said came to the front, in order,
    /// whether or not a look saw them (the foreground event of Windows).
    pub front_events: Rc<RefCell<Vec<u64>>>,
    last_other: Option<u64>,
}

impl FakeAccessibility {
    fn tracked_front(&mut self) -> Option<u64> {
        match *self.raw_front.borrow() {
            None => *self.front.borrow(),
            Some((w, false)) => {
                self.last_other = Some(w);
                Some(w)
            }
            Some((_, true)) => {
                if let Some(w) = self.front_events.borrow().last() {
                    self.last_other = Some(*w);
                }
                self.last_other
            }
        }
    }
}

impl Accessibility for FakeAccessibility {
    fn forget_controls(&mut self) {
        *self.control_forgets.borrow_mut() += 1;
    }
    fn controls(&mut self, target: Option<TargetBinding>) -> Result<ActiveControls, String> {
        self.control_reads.borrow_mut().push(target);
        if self.raw_front.borrow().is_some() && self.tracked_front().is_none() {
            return Err(crate::controls::OWN_WINDOW.into());
        }
        self.controls
            .borrow()
            .clone()
            .unwrap_or_else(|| Err(crate::controls::UNSUPPORTED.into()))
    }
    fn front_window(&mut self) -> Option<u64> {
        self.tracked_front()
    }
    fn lists_controls(&self) -> bool {
        self.controls.borrow().is_some()
    }
    fn tree(&mut self, target: TargetBinding, _region: [f64; 4], _frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.reads.borrow_mut().push(target);
        Ok(self.tree.borrow().clone())
    }
    fn act(&mut self, _target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        let name = element.title.clone().or(element.label.clone()).unwrap_or_default();
        self.acted.borrow_mut().push((name, action.clone()));
        Ok(match action {
            AxAction::Press => "ax-press",
            AxAction::Focus => "ax-focus",
            AxAction::Insert(_) => "ax-insert",
        })
    }
    fn focused(&mut self, target: Option<TargetBinding>) -> Option<Focused> {
        self.focus_reads.borrow_mut().push(target);
        self.focus.borrow().clone()
    }
    fn at(&mut self, at: [f64; 2], target: Option<TargetBinding>) -> Option<Focused> {
        self.under_reads.borrow_mut().push((at, target));
        self.under.borrow().clone()
    }
    fn names_points(&self) -> bool {
        *self.points.borrow()
    }
}

/// Every point `at` was asked about, with the target it was asked for.
pub type PointReads = Rc<RefCell<Vec<([f64; 2], Option<TargetBinding>)>>>;

/// What the fake launcher answers to `open`: Some makes the input backend
/// say it can open (`open` capability), and every request is recorded as
/// (text, mode, target name).
pub type FakeOpener = Rc<RefCell<Option<Box<dyn FnMut(&OpenRequest) -> Result<OpenOutcome, String>>>>>;
/// What the fake opened: text, mode and the target's name.
pub type FakeOpened = Rc<RefCell<Vec<(String, Mode, Option<String>)>>>;

/// Records what would be posted and what the agent would hold. `fail_after`
/// makes the next post stop after that many events, like a SendInput call
/// that Windows cuts short; the fake then releases, as a real backend must.
#[derive(Default)]
pub struct FakeInput {
    pub posted: Rc<RefCell<Vec<(Mode, PlannedEvent)>>>,
    pub held: Rc<RefCell<Held>>,
    /// Every release, with what it let go of.
    pub released: Rc<RefCell<Vec<Vec<String>>>>,
    pub fail_after: Rc<RefCell<Option<usize>>>,
    pub opener: FakeOpener,
    pub opened: FakeOpened,
    /// Drive mode: a single left click counts as acted on without the
    /// pointer (`hands_off`, `observed.via` ax-press); every batch asked about.
    pub hands_off: Rc<RefCell<bool>>,
    pub hands_off_asks: Rc<RefCell<u32>>,
    /// The control changed between the session's question and the post:
    /// the post can no longer act without the pointer.
    pub hands_off_gone: Rc<RefCell<bool>>,
    /// `require_hands_off` as set for each post, in order.
    pub hands_off_required: Rc<RefCell<Vec<bool>>>,
    /// Where the person's pointer is after the real input posted so far:
    /// None until a real move. A step done through UI Automation leaves it.
    pub cursor: Rc<RefCell<Option<[f64; 2]>>>,
    /// A backend that cannot read the pointer at all (see `Input::reads_pointer`).
    pub blind: Rc<RefCell<bool>>,
    /// A step without the pointer ends `ax_uncertain` (the person pressed a key meanwhile).
    pub uncertain: Rc<RefCell<bool>>,
    require: bool,
}

impl FakeInput {
    fn can_hands_off(&self, events: &[PlannedEvent], mode: Mode) -> bool {
        mode == Mode::Drive && *self.hands_off.borrow() && crate::plan::single_left_click(events).is_some() && self.held.borrow().is_empty()
    }
}

impl Input for FakeInput {
    fn hands_off(&mut self, events: &[PlannedEvent], mode: Mode, _target: Option<TargetBinding>) -> bool {
        *self.hands_off_asks.borrow_mut() += 1;
        self.can_hands_off(events, mode)
    }
    fn pointer_position(&self) -> Option<[f64; 2]> {
        (!*self.blind.borrow()).then(|| *self.cursor.borrow()).flatten()
    }
    fn reads_pointer(&self) -> bool {
        !*self.blind.borrow()
    }
    fn require_hands_off(&mut self, on: bool) {
        if on {
            self.hands_off_required.borrow_mut().push(true);
        }
        self.require = on;
    }
    fn can_open(&self) -> bool {
        self.opener.borrow().is_some()
    }
    fn open(&mut self, req: &OpenRequest) -> Result<OpenOutcome, String> {
        self.opened
            .borrow_mut()
            .push((req.text.to_string(), req.mode, req.target.map(|(_, n)| n.to_string())));
        match self.opener.borrow_mut().as_mut() {
            Some(open) => open(req),
            None => Err(crate::open::UNSUPPORTED.into()),
        }
    }
    fn name(&self) -> &'static str {
        "fake"
    }
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        assert!(
            !mode.posts_nothing(),
            "dry-run and guide must never reach an input backend"
        );
        let hands_off = self.can_hands_off(events, mode) && !*self.hands_off_gone.borrow();
        if self.require && !hands_off {
            // Promised without the pointer: never the real pointer now.
            return Err("not_hands_off: the control changed before it could be pressed (fake)".into());
        }
        if hands_off && *self.uncertain.borrow() {
            return Err("ax_uncertain: interrupted: user input while Heffy was pressing (fake)".into());
        }
        if hands_off {
            // Through UI Automation: no event reaches the pointer or the
            // keyboard, so nothing is recorded and the pointer stays put.
            return Ok("ax-press");
        }
        let cut = self.fail_after.borrow_mut().take();
        for e in events.iter().take(cut.unwrap_or(usize::MAX)) {
            self.posted.borrow_mut().push((mode, e.clone()));
            self.held.borrow_mut().apply(e);
            if let PlannedEvent::MouseMove { x, y } = e {
                *self.cursor.borrow_mut() = Some([*x, *y]);
            }
        }
        if cut.is_some_and(|n| n < events.len()) {
            self.release_all()?;
            return Err("input: blocked part way (fake)".into());
        }
        Ok(if mode == Mode::Background && target.is_some() {
            "pid-events"
        } else {
            "hid-events"
        })
    }
    fn held(&self) -> Vec<String> {
        self.held.borrow().names()
    }
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        let ups = self.held.borrow().release_events();
        self.release_with(ups)
    }
    fn let_go(&mut self) -> Result<Vec<String>, String> {
        let ups = self.held.borrow().let_go_events();
        self.release_with(ups)
    }
}

impl FakeInput {
    fn release_with(&mut self, ups: Vec<PlannedEvent>) -> Result<Vec<String>, String> {
        let names = self.held.borrow().names();
        let mode = self.posted.borrow().last().map(|(m, _)| *m).unwrap_or(Mode::Drive);
        self.posted.borrow_mut().extend(ups.into_iter().map(|e| (mode, e)));
        self.held.borrow_mut().clear();
        self.released.borrow_mut().push(names.clone());
        Ok(names)
    }
}

#[derive(Default, Clone)]
pub struct FakeProbe {
    pub alive: Rc<RefCell<HashMap<u32, u64>>>,
}

impl ProcessProbe for FakeProbe {
    fn start_time(&self, pid: u32) -> Option<u64> {
        self.alive.borrow().get(&pid).copied()
    }
}

/// Handles to inspect the fakes after they are boxed into `Backends`.
pub struct FakeHandles {
    pub grabs: Rc<RefCell<u32>>,
    pub tree: Rc<RefCell<Vec<AxNode>>>,
    pub acted: Rc<RefCell<Vec<(String, AxAction)>>>,
    pub ax_reads: Rc<RefCell<Vec<TargetBinding>>>,
    pub posted: Rc<RefCell<Vec<(Mode, PlannedEvent)>>>,
    pub held: Rc<RefCell<Held>>,
    pub released: Rc<RefCell<Vec<Vec<String>>>>,
    pub fail_after: Rc<RefCell<Option<usize>>>,
    pub alive: Rc<RefCell<HashMap<u32, u64>>>,
    pub focus: Rc<RefCell<Option<Focused>>>,
    pub focus_reads: Rc<RefCell<Vec<Option<TargetBinding>>>>,
    pub under: Rc<RefCell<Option<Focused>>>,
    pub under_reads: PointReads,
    pub points: Rc<RefCell<bool>>,
    pub opener: FakeOpener,
    pub opened: FakeOpened,
    /// What the fake capture reports as the pointer (None: no state of its own).
    pub pointer: Rc<RefCell<Option<[f64; 2]>>>,
    pub controls: Rc<RefCell<Option<Result<ActiveControls, String>>>>,
    pub control_reads: Rc<RefCell<Vec<Option<TargetBinding>>>>,
    pub front: Rc<RefCell<Option<u64>>>,
    pub control_forgets: Rc<RefCell<u32>>,
    pub raw_front: Rc<RefCell<Option<(u64, bool)>>>,
    pub front_events: Rc<RefCell<Vec<u64>>>,
    pub hands_off: Rc<RefCell<bool>>,
    pub hands_off_asks: Rc<RefCell<u32>>,
    /// The control changed between the session's question and the post:
    /// the post can no longer act without the pointer.
    pub hands_off_gone: Rc<RefCell<bool>>,
    /// `require_hands_off` as set for each post, in order.
    pub hands_off_required: Rc<RefCell<Vec<bool>>>,
    /// Where the person's pointer is (see `FakeInput::cursor`).
    pub cursor: Rc<RefCell<Option<[f64; 2]>>>,
    pub blind: Rc<RefCell<bool>>,
    pub uncertain: Rc<RefCell<bool>>,
}

/// Fake backends. `target` makes the fake capture report frames from that
/// app instance and lists one window for it; it is also alive in the probe.
pub fn backends(target: Option<TargetBinding>) -> (Backends, FakeHandles) {
    let mut capture = FakeCapture::new();
    let probe = FakeProbe::default();
    if let Some(t) = target {
        capture.owner = Some(t);
        capture.windows.push(WindowInfo {
            owner: t,
            rect: [100.0, 100.0, 800.0, 500.0],
            on_screen: true,
        });
        probe.alive.borrow_mut().insert(t.pid, t.start_time);
    }
    let ax = FakeAccessibility::default();
    let input = FakeInput::default();
    let handles = FakeHandles {
        grabs: capture.grabs.clone(),
        tree: ax.tree.clone(),
        acted: ax.acted.clone(),
        ax_reads: ax.reads.clone(),
        posted: input.posted.clone(),
        held: input.held.clone(),
        released: input.released.clone(),
        fail_after: input.fail_after.clone(),
        alive: probe.alive.clone(),
        focus: ax.focus.clone(),
        focus_reads: ax.focus_reads.clone(),
        under: ax.under.clone(),
        under_reads: ax.under_reads.clone(),
        points: ax.points.clone(),
        opener: input.opener.clone(),
        opened: input.opened.clone(),
        pointer: capture.pointer.clone(),
        controls: ax.controls.clone(),
        control_reads: ax.control_reads.clone(),
        front: ax.front.clone(),
        control_forgets: ax.control_forgets.clone(),
        raw_front: ax.raw_front.clone(),
        front_events: ax.front_events.clone(),
        hands_off: input.hands_off.clone(),
        hands_off_asks: input.hands_off_asks.clone(),
        hands_off_gone: input.hands_off_gone.clone(),
        hands_off_required: input.hands_off_required.clone(),
        cursor: input.cursor.clone(),
        blind: input.blind.clone(),
        uncertain: input.uncertain.clone(),
    };
    (
        Backends {
            capture: Box::new(capture),
            ax: Box::new(ax),
            input: Box::new(input),
            probe: Box::new(probe),
        },
        handles,
    )
}
