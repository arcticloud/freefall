//! Real tasks on a real Windows desktop against a real brain and model: the
//! drive and background backends doing what a user asks, on windows this
//! test starts itself (the fixture app, a fresh Notepad). Nothing else is
//! clicked or typed into: Private mode binds the session to the test's own
//! process, and full-screen runs click only on the fixture, which sits
//! top-most where the agent looks.
//!
//! The binary still refuses `--mode drive` (no consent UI, runner.rs), so
//! this builds the session the way the app will: drive consent given, the
//! low-level hooks attached (Esc twice stops everything), confirmations
//! denied as in a headless client.
//!
//! Runs only with FREEFALL_WINDOWS_LIVE_BRAIN set to the brain's URL, e.g.
//! `ws://127.0.0.1:8793/v1/session` (a brain started by hand needs
//! FREEFALL_DRIVE_ALLOWED=true for drive). One test per process, as CI runs
//! the e2e tests: `cargo test -p freefall-windows --test live_brain --
//! --exact NAME --test-threads=1 --nocapture`. Each run prints what the agent
//! did, step by step.
#![cfg(windows)]

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Accessibility, AxAction, Focused, Input};
use freefall_client_core::open::{OpenOutcome, OpenRequest};
use freefall_client_core::plan::PlannedEvent;
use freefall_client_core::privacy::{AxNode, CaptureScope, TargetBinding};
use freefall_client_core::protocol::{AxElement, BrainEvent, Mode};
use freefall_client_core::safety::ConfirmPolicy;
use freefall_client_core::transport::WsTransport;
use freefall_client_core::{Client, ClientConfig};
use freefall_windows::{CLIENT_NAME, win, winlist};
use windows::Win32::Foundation::HWND;

fn brain_url() -> Option<String> {
    match std::env::var("FREEFALL_WINDOWS_LIVE_BRAIN") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("skipped: set FREEFALL_WINDOWS_LIVE_BRAIN=ws://127.0.0.1:PORT/v1/session");
            None
        }
    }
}

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Fixture {
    _proc: Proc,
    pid: u32,
    out: Receiver<String>,
}

fn fixture(args: &[String]) -> Fixture {
    let mut child = Command::new(env!("CARGO_BIN_EXE_freefall-fixture"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the fixture");
    let (tx, out) = channel();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let ready = out.recv_timeout(Duration::from_secs(10)).expect("fixture not ready");
    let pid = ready
        .strip_prefix("ready pid=")
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("{ready:?}"));
    Fixture {
        _proc: Proc(child),
        pid,
        out,
    }
}

fn binding(pid: u32) -> TargetBinding {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(start_time) = win::probe::start_time(pid) {
            let t = TargetBinding { pid, start_time };
            if top_window(t).is_some() {
                return t;
            }
        }
        assert!(Instant::now() < deadline, "no window of pid {pid}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn top_window(target: TargetBinding) -> Option<(HWND, [f64; 4])> {
    winlist::paint_order(&win::probe::windows(), target)
        .last()
        .map(|(h, r)| (win::probe::hwnd(*h), *r))
}

/// Test setup only: bring the test's own window forward (the agent's keys
/// go to the window in front, and Private drive refuses keys otherwise).
fn to_front(h: HWND) -> bool {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    };
    for _ in 0..20 {
        // SAFETY: plain window calls; the input queues are detached again.
        unsafe {
            if GetForegroundWindow() == h {
                return true;
            }
            let theirs = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let mine = GetCurrentThreadId();
            let attached = theirs != 0 && theirs != mine && AttachThreadInput(mine, theirs, true).as_bool();
            let _ = BringWindowToTop(h);
            let _ = SetForegroundWindow(h);
            if attached {
                let _ = AttachThreadInput(mine, theirs, false);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Puts the pointer back where it was.
struct PointerBack(windows::Win32::Foundation::POINT);

impl PointerBack {
    fn save() -> PointerBack {
        let mut p = windows::Win32::Foundation::POINT::default();
        // SAFETY: a valid out pointer.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) };
        PointerBack(p)
    }
}

impl Drop for PointerBack {
    fn drop(&mut self) {
        // SAFETY: moves the pointer only.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetCursorPos(self.0.x, self.0.y) };
    }
}

type Steps = Rc<RefCell<Vec<String>>>;

/// Logs every post and its outcome.
struct LoggedInput {
    inner: Box<dyn Input>,
    steps: Steps,
    t0: Instant,
    /// Set just before a line of typed text longer than 40 characters goes out.
    typing: Arc<AtomicBool>,
}

fn short(events: &[PlannedEvent]) -> String {
    let all: Vec<String> = events.iter().map(ToString::to_string).collect();
    all.join(", ")
}

impl Input for LoggedInput {
    fn name(&self) -> &'static str {
        self.inner.name()
    }
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        if events
            .iter()
            .any(|e| matches!(e, PlannedEvent::Unicode { text } if text.chars().count() > 40))
        {
            self.typing.store(true, Ordering::SeqCst);
        }
        let r = self.inner.post(events, mode, target);
        let line = format!(
            "{:6.2}s post [{}] -> {:?}",
            self.t0.elapsed().as_secs_f64(),
            short(events),
            r
        );
        eprintln!("{line}");
        self.steps.borrow_mut().push(line);
        r
    }
    fn held(&self) -> Vec<String> {
        self.inner.held()
    }
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.inner.release_all()
    }
    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.inner.let_go()
    }
    fn can_open(&self) -> bool {
        self.inner.can_open()
    }
    fn open(&mut self, req: &OpenRequest) -> Result<OpenOutcome, String> {
        let r = self.inner.open(req);
        let line = format!("{:6.2}s open {:?} -> {r:?}", self.t0.elapsed().as_secs_f64(), req.text);
        eprintln!("{line}");
        self.steps.borrow_mut().push(line);
        r
    }
}

/// Logs every element action and its outcome.
struct LoggedAx {
    inner: Box<dyn Accessibility>,
    steps: Steps,
    t0: Instant,
}

impl Accessibility for LoggedAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.inner.tree(target, region, frame)
    }
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        let r = self.inner.act(target, element, action);
        let line = format!(
            "{:6.2}s ax {action:?} on {} {:?} -> {r:?}",
            self.t0.elapsed().as_secs_f64(),
            element.role,
            element.title
        );
        eprintln!("{line}");
        self.steps.borrow_mut().push(line);
        r
    }
    fn focused(&mut self, target: Option<TargetBinding>) -> Option<Focused> {
        // FREEFALL_LIVE_NO_FOCUS=1: a control run, as a client that does not
        // report focus (the brain then asks before a space or Return).
        if std::env::var("FREEFALL_LIVE_NO_FOCUS").as_deref() == Ok("1") {
            return None;
        }
        self.inner.focused(target)
    }
}

struct Run {
    done: bool,
    /// Esc twice stopped it.
    stopped: bool,
    steps: Vec<String>,
    /// The confirmations the brain asked for (`confirm APPROVED: summary`).
    confirms: Vec<String>,
}

/// The user, while the agent types a long line: Esc twice, untagged, only
/// ever into `window` (the test's own). Returns whether both went out.
fn user_escape_twice_while_typing(typing: Arc<AtomicBool>, window: HWND) -> std::thread::JoinHandle<bool> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let window = window.0 as isize;
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !typing.load(Ordering::SeqCst) {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(500));
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ESCAPE,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        for _ in 0..2 {
            // SAFETY: a plain read.
            if unsafe { GetForegroundWindow() }.0 as isize != window {
                return false;
            }
            let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
            // SAFETY: two initialized keyboard records.
            unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
            std::thread::sleep(Duration::from_millis(80));
        }
        true
    })
}

/// One task, start to end, the way the app runs it: frames about once a
/// second, the brain's commands through the real backends, Esc twice
/// watched by the hooks.
fn run(mode: Mode, target: Option<(TargetBinding, &str)>, task: &str, budget: Duration, approve: bool) -> Run {
    run_with(mode, target, task, budget, approve, Arc::new(AtomicBool::new(false)))
}

fn run_with(
    mode: Mode,
    target: Option<(TargetBinding, &str)>,
    task: &str,
    budget: Duration,
    approve: bool,
    typing: Arc<AtomicBool>,
) -> Run {
    let url = brain_url().unwrap();
    let t0 = Instant::now();
    let steps: Steps = Rc::new(RefCell::new(Vec::new()));
    let mut b = win::backends(target.map(|(t, _)| t), mode == Mode::Background).unwrap();
    b.input = Box::new(LoggedInput {
        inner: b.input,
        steps: steps.clone(),
        t0,
        typing,
    });
    b.ax = Box::new(LoggedAx {
        inner: b.ax,
        steps: steps.clone(),
        t0,
    });
    let monitor = win::monitor::Monitor::start().unwrap();
    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = mode;
    cfg.drive_consent = mode == Mode::Drive;
    if approve {
        cfg.confirm = ConfirmPolicy::Approve;
    }
    if let Some((binding, name)) = target {
        let display = b
            .capture
            .displays()
            .iter()
            .find(|d| {
                let (_, r) = top_window(binding).unwrap();
                let (cx, cy) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
                (d.origin[0]..d.origin[0] + d.width_pt).contains(&cx)
                    && (d.origin[1]..d.origin[1] + d.height_pt).contains(&cy)
            })
            .map(|d| d.id)
            .unwrap_or(1);
        cfg.scope = CaptureScope::Private {
            display,
            binding,
            name: name.into(),
        };
    }
    let t = WsTransport::connect(&url, Duration::from_secs(5)).unwrap();
    let mut c = Client::new(cfg, t, b);
    c.set_user_monitor(Box::new(move || monitor.drain()));
    let created = c.start(Duration::from_secs(10)).unwrap();
    eprintln!(
        "session {} with {} mode {}",
        created.session,
        created.brain,
        mode.as_str()
    );
    assert!(c.capture_once().unwrap(), "first frame: {:?}", c.log);
    // client.state as the app sends it: the app in front and the focused
    // element of the target, so the brain need not ask before keys.
    c.report_state(None).unwrap();
    c.send_text(task).unwrap();
    eprintln!("task: {task}");
    let deadline = Instant::now() + budget;
    let mut last = Instant::now();
    let mut done = false;
    while Instant::now() < deadline {
        c.poll_user().unwrap();
        if c.stopped() {
            eprintln!("stopped: Esc twice");
            break;
        }
        match c.pump(Duration::from_millis(100)) {
            Ok(Some(BrainEvent::TaskUpdated(t))) => {
                eprintln!("{:6.2}s task {}: {}", t0.elapsed().as_secs_f64(), t.state, t.title);
                if t.state == "done" {
                    done = true;
                    break;
                }
                if t.state == "stopped" {
                    break;
                }
            }
            Ok(_) => {}
            Err(e) => panic!("session: {e}"),
        }
        if last.elapsed() >= Duration::from_secs(1) {
            let _ = c.capture_once();
            last = Instant::now();
        }
        c.report_state(None).unwrap();
    }
    // The user's input that ended the task (the brain may stop it on the
    // first Esc, before the loop saw the second): read it once more.
    std::thread::sleep(Duration::from_millis(200));
    let _ = c.poll_user();
    if c.stopped() {
        eprintln!("stopped: Esc pressed twice");
    }
    let released = c.release_input();
    for r in &c.results {
        let line = format!(
            "result {} ok={} {} {}",
            r.cmd_id,
            r.ok,
            r.error.as_deref().unwrap_or_default(),
            r.observed.as_ref().map(|o| o.to_string()).unwrap_or_default()
        );
        eprintln!("{line}");
    }
    for s in &c.said {
        eprintln!("say: {s}");
    }
    for l in &c.log {
        eprintln!("log: {l}");
    }
    if !released.is_empty() {
        eprintln!("released: {released:?}");
    }
    eprintln!(
        "{} in {:.1}s",
        if done { "DONE" } else { "NOT DONE" },
        t0.elapsed().as_secs_f64()
    );
    let steps = steps.borrow().clone();
    let confirms = c.log.iter().filter(|l| l.starts_with("confirm ")).cloned().collect();
    Run {
        done,
        stopped: c.stopped(),
        steps,
        confirms,
    }
}

fn pressed(fx: &Fixture) -> Vec<String> {
    fx.out.try_iter().filter(|l| l.starts_with("pressed")).collect()
}

const FIXTURE_TASK: &str = "Type hello in the Name field and then press the Press me button.";

#[test]
fn drive_fills_the_fixture() {
    if brain_url().is_none() {
        return;
    }
    win::init().unwrap();
    let _back = PointerBack::save();
    let fx = fixture(&["--topmost".into()]);
    let target = binding(fx.pid);
    assert!(to_front(top_window(target).unwrap().0), "the fixture is not in front");
    let r = run(
        Mode::Drive,
        Some((target, "freefall-fixture")),
        FIXTURE_TASK,
        Duration::from_secs(120),
        false,
    );
    std::thread::sleep(Duration::from_millis(300));
    let presses = pressed(&fx);
    eprintln!("fixture: {presses:?}");
    assert!(r.done, "{:?}", r.steps);
    assert!(presses.iter().any(|p| p == "pressed name=hello"), "{presses:?}");
}

/// Test setup only: keyboard focus on one of the fixture's own controls,
/// through UI Automation.
fn focus_control(window: HWND, id: i32) {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};
    use windows::Win32::UI::WindowsAndMessaging::GetDlgItem;
    // SAFETY: UIA client calls on this thread (COM initialized by win::init),
    // on a child of the test's own window.
    unsafe {
        let child = GetDlgItem(Some(window), id).unwrap();
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
        uia.ElementFromHandle(child).unwrap().SetFocus().unwrap();
    }
    std::thread::sleep(Duration::from_millis(300));
}

/// What the fixture shows: the Name field's text and whether it is in front.
fn fixture_seen(window: HWND, target: TargetBinding) -> String {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{GetDlgItem, GetForegroundWindow, SendMessageW, WM_GETTEXT};
    let mut buf = [0u16; 256];
    // SAFETY: reads the test's own fixture; the buffer outlives the call.
    let (n, front) = unsafe {
        let child = GetDlgItem(Some(window), 1).unwrap();
        let n = SendMessageW(
            child,
            WM_GETTEXT,
            Some(WPARAM(buf.len())),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        );
        (n.0.max(0) as usize, GetForegroundWindow() == window)
    };
    let focus = win::backends(Some(target), false).unwrap().ax.focused(Some(target));
    format!(
        "name={:?} in_front={front} focus={focus:?}",
        String::from_utf16_lossy(&buf[..n.min(buf.len())])
    )
}

/// Drive types "hello world" (a space) into the focused Name field and
/// then presses Return on the focused button, and the brain asks nothing:
/// the client reports what has focus (client.state ax_focus), so neither
/// the space nor Return goes to an unknown element.
#[test]
fn drive_types_and_presses_return_with_known_focus() {
    if brain_url().is_none() {
        return;
    }
    win::init().unwrap();
    let _back = PointerBack::save();
    let fx = fixture(&["--topmost".into()]);
    let target = binding(fx.pid);
    let (window, _) = top_window(target).unwrap();
    assert!(to_front(window), "the fixture is not in front");
    let bound = Some((target, "freefall-fixture"));

    focus_control(window, 1);
    eprintln!("fixture before typing: {}", fixture_seen(window, target));
    let typed = run(
        Mode::Drive,
        bound,
        "The Name field already has keyboard focus. Type hello world into it with the keyboard. Do not click.",
        Duration::from_secs(50),
        false,
    );
    eprintln!("confirmations while typing: {:?}", typed.confirms);
    std::thread::sleep(Duration::from_millis(300));
    eprintln!("fixture after typing: {}", fixture_seen(window, target));

    assert!(to_front(window), "the fixture is not in front");
    focus_control(window, 3);
    eprintln!("fixture before Return: {}", fixture_seen(window, target));
    let pressed_return = run(
        Mode::Drive,
        bound,
        "The Press me button already has keyboard focus. Press Return once to activate it. Do not click.",
        Duration::from_secs(50),
        false,
    );
    eprintln!("confirmations on Return: {:?}", pressed_return.confirms);
    std::thread::sleep(Duration::from_millis(300));
    let presses = pressed(&fx);
    eprintln!("fixture: {presses:?}");
    assert!(typed.done, "{:?}", typed.steps);
    assert!(pressed_return.done, "{:?}", pressed_return.steps);
    assert!(typed.confirms.is_empty() && pressed_return.confirms.is_empty());
    assert!(
        !pressed_return.steps.iter().any(|s| s.contains("mouse_down")),
        "Return pressed it, not a click: {:?}",
        pressed_return.steps
    );
    assert!(presses.iter().any(|p| p == "pressed name=hello world"), "{presses:?}");
}

#[test]
fn background_fills_the_fixture() {
    if brain_url().is_none() {
        return;
    }
    win::init().unwrap();
    let fx = fixture(&[]);
    let target = binding(fx.pid);
    let r = run(
        Mode::Background,
        Some((target, "freefall-fixture")),
        FIXTURE_TASK,
        Duration::from_secs(120),
        false,
    );
    std::thread::sleep(Duration::from_millis(300));
    let presses = pressed(&fx);
    eprintln!("fixture: {presses:?}");
    assert!(r.done, "{:?}", r.steps);
    assert!(presses.iter().any(|p| p == "pressed name=hello"), "{presses:?}");
}

/// Full screen, drive, the fixture on the last monitor and the pointer
/// there: the agent sees that monitor and its clicks land on it.
#[test]
fn full_screen_drive_on_another_monitor() {
    if brain_url().is_none() {
        return;
    }
    win::init().unwrap();
    let _back = PointerBack::save();
    let displays = win::backends(None, false).unwrap().capture.displays();
    let d = displays.last().unwrap().clone();
    let at = (d.origin[0] as i32 + 300, d.origin[1] as i32 + 300);
    let fx = fixture(&["--at".into(), at.0.to_string(), at.1.to_string(), "--topmost".into()]);
    let target = binding(fx.pid);
    assert!(to_front(top_window(target).unwrap().0), "the fixture is not in front");
    // The pointer on that monitor, beside the fixture.
    // SAFETY: moves the pointer only.
    unsafe { windows::Win32::UI::WindowsAndMessaging::SetCursorPos(at.0 + 600, at.1 + 100) }.unwrap();
    eprintln!("fixture on display {} at {at:?}", d.id);
    let task = "In the Freefall Fixture window, type hello in the Name field and then press the Press me button.";
    let r = run(Mode::Drive, None, task, Duration::from_secs(120), false);
    std::thread::sleep(Duration::from_millis(300));
    let presses = pressed(&fx);
    eprintln!("fixture: {presses:?}");
    assert!(r.done, "{:?}", r.steps);
    assert!(presses.iter().any(|p| p == "pressed name=hello"), "{presses:?}");
}

/// The text of Notepad's document, through UI Automation's TextPattern.
fn notepad_text(window: HWND) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationTextPattern, TreeScope_Descendants, UIA_ControlTypePropertyId,
        UIA_DocumentControlTypeId, UIA_TextPatternId,
    };
    // SAFETY: UIA client calls on this thread (COM initialized by win::init).
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let root = uia.ElementFromHandle(window).ok()?;
        let cond = uia
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0))
            .ok()?;
        let doc = root.FindFirst(TreeScope_Descendants, &cond).ok()?;
        let text: IUIAutomationTextPattern = doc.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        Some(text.DocumentRange().ok()?.GetText(-1).ok()?.to_string())
    }
}

/// Files under Notepad's session folder, so a test leaves none behind.
fn notepad_state() -> Vec<std::path::PathBuf> {
    let Ok(base) = std::env::var("LOCALAPPDATA") else {
        return Vec::new();
    };
    let root = std::path::Path::new(&base).join(r"Packages\Microsoft.WindowsNotepad_8wekyb3d8bbwe\LocalState");
    let mut out = Vec::new();
    for sub in ["TabState", "WindowState"] {
        if let Ok(rd) = std::fs::read_dir(root.join(sub)) {
            out.extend(rd.filter_map(Result::ok).map(|e| e.path()));
        }
    }
    out
}

fn notepad_pids() -> Vec<u32> {
    win::probe::windows()
        .into_iter()
        .map(|(_, w)| w.owner.pid)
        .filter(|pid| win::probe::image_path(*pid).is_some_and(|p| winlist::exe_matches(&p, "notepad")))
        .collect()
}

/// Drive types punctuation and Cyrillic into a fresh Notepad (Windows 11's,
/// where one burst of SendInput once dropped characters).
#[test]
fn drive_types_unicode_into_notepad() {
    if brain_url().is_none() {
        return;
    }
    win::init().unwrap();
    if !notepad_pids().is_empty() {
        eprintln!("skipped: a Notepad is already open; this test only types into one it starts");
        return;
    }
    let _back = PointerBack::save();
    let before = notepad_state();
    let dir = std::path::Path::new(r"C:\tmp\ff-h\notepad");
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join(format!("drive-{}.txt", std::process::id()));
    std::fs::write(&file, "").unwrap();
    let launcher = Command::new("notepad.exe").arg(&file).spawn().unwrap();
    drop(launcher);
    let deadline = Instant::now() + Duration::from_secs(20);
    let pid = loop {
        if let Some(pid) = notepad_pids().first() {
            break *pid;
        }
        assert!(Instant::now() < deadline, "Notepad did not open");
        std::thread::sleep(Duration::from_millis(200));
    };
    let target = binding(pid);
    let (window, _) = top_window(target).unwrap();
    assert!(to_front(window), "Notepad is not in front");
    let wanted = "Привет, мир! Hello; (test) 100% done, ёЁ.";
    let task = format!("Click in the Notepad text area and type exactly this text: {wanted}");
    // Typing a space presses whatever has focus; until the client's focus
    // report follows the agent's click, the brain may ask first. The user
    // says yes here, as they would on the app's confirmation pill.
    let r = run(
        Mode::Drive,
        Some((target, "notepad")),
        &task,
        Duration::from_secs(150),
        true,
    );
    std::thread::sleep(Duration::from_millis(500));
    let text = notepad_text(window).unwrap_or_default();
    eprintln!("notepad text: {text:?}");
    // Close without saving and leave no Notepad state behind.
    let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).output();
    std::thread::sleep(Duration::from_millis(1000));
    for p in notepad_state() {
        if !before.contains(&p) {
            let _ = std::fs::remove_file(&p);
        }
    }
    let _ = std::fs::remove_file(&file);
    assert!(r.done, "{:?}", r.steps);
    assert!(text.contains(wanted), "typed {text:?}");
}

/// Esc twice by the user while the agent types a long line in drive mode:
/// the line stops at the next character, held keys are let go, and the
/// whole session stops. Full screen on the fixture's monitor, so the agent
/// types with SendInput (in Private mode it may set the field's value
/// through UI Automation instead); one word, so no space asks first.
#[test]
fn escape_twice_stops_a_drive_run_mid_line() {
    if brain_url().is_none() {
        return;
    }
    win::init().unwrap();
    let _back = PointerBack::save();
    let displays = win::backends(None, false).unwrap().capture.displays();
    let d = displays.last().unwrap().clone();
    let at = (d.origin[0] as i32 + 300, d.origin[1] as i32 + 300);
    let fx = fixture(&["--at".into(), at.0.to_string(), at.1.to_string(), "--topmost".into()]);
    let target = binding(fx.pid);
    let (window, _) = top_window(target).unwrap();
    assert!(to_front(window), "the fixture is not in front");
    // SAFETY: moves the pointer only.
    unsafe { windows::Win32::UI::WindowsAndMessaging::SetCursorPos(at.0 + 600, at.1 + 100) }.unwrap();
    let line = "Thequickbrownfoxjumpsoverthelazydog".repeat(6);
    let task = format!("In the Freefall Fixture window, click the Name field and type this exact text into it: {line}");
    let typing = Arc::new(AtomicBool::new(false));
    let user = user_escape_twice_while_typing(typing.clone(), window);
    let r = run_with(Mode::Drive, None, &task, Duration::from_secs(120), false, typing);
    assert!(
        user.join().unwrap(),
        "no Esc was sent (typing never started, or the fixture left the front)"
    );
    assert!(!r.done, "the task never finished: {:?}", r.steps);
    assert!(r.stopped, "Esc twice stops the session: {:?}", r.steps);
    assert!(
        r.steps
            .iter()
            .any(|s| s.contains("unicode") && s.contains("interrupted")),
        "the long line was cut short: {:?}",
        r.steps
    );
    // The press below is the test's own, to read what was typed.
    let mut input = win::backends(Some(target), false).unwrap().input;
    let (_, rect) = top_window(target).unwrap();
    let (bx, by) = (rect[0] + 171.0, rect[1] + 128.0);
    input
        .post(
            &[
                PlannedEvent::MouseMove { x: bx, y: by },
                PlannedEvent::MouseDown {
                    button: freefall_client_core::lines::Button::Left,
                },
                PlannedEvent::MouseUp {
                    button: freefall_client_core::lines::Button::Left,
                },
            ],
            Mode::Drive,
            Some(target),
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let typed = pressed(&fx).pop().unwrap_or_default();
    let n = typed.trim_start_matches("pressed name=").chars().count();
    eprintln!("typed {n} of {} characters before Esc twice", line.chars().count());
    assert!(n < line.chars().count(), "{typed}");
}
