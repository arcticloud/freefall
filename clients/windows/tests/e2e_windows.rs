//! End to end on a real Windows desktop (the windows-latest runner): the real
//! backends against the Win32 fixture app and the real brain with a scripted
//! fake model. Private mode, background mode: the client reads the fixture's
//! UI Automation tree, the scripted planner types into the Name field and
//! presses the button by element number, and the fixture reports the press.
//! Also: a full-screen frame, and the hooks seeing Esc twice.
//!
//! These inject input and capture the screen, so they only run when
//! FREEFALL_WINDOWS_E2E=1 (CI sets it); elsewhere they return at once. With
//! it set, the Private-mode test needs FREEFALL_PYTHON pointing at a Python
//! with the brain installed, and fails without it rather than skipping.
#![cfg(windows)]

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Accessibility, AxAction, Backends, Capture, Frame};
use freefall_client_core::lines::Button;
use freefall_client_core::plan::PlannedEvent;
use freefall_client_core::privacy::{self, AxNode, CapturePlan, CaptureScope, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{AxElement, BrainEvent, DisplayInfo, Mode};
use freefall_client_core::safety::{Decision, InputArbiter};
use freefall_client_core::transport::{Incoming, MemTransport, Transport, WsTransport, mem_pair};
use freefall_client_core::{Client, ClientConfig};
use freefall_windows::{CLIENT_NAME, win};
use serde_json::{Value, json};
use windows::Win32::Foundation::HWND;

const SECRET: &str = "fixture-secret-7f3a";

fn enabled() -> bool {
    if std::env::var("FREEFALL_WINDOWS_E2E").as_deref() != Ok("1") {
        eprintln!("skipped: set FREEFALL_WINDOWS_E2E=1 on a Windows desktop you can give to the test");
        return false;
    }
    true
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn lines(child: &mut Child) -> Receiver<String> {
    let (tx, rx) = channel();
    let out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

/// The real brain with the scripted fake model, reading its replies from `script`.
/// Only called once `enabled()`: with FREEFALL_WINDOWS_E2E=1 a missing
/// FREEFALL_PYTHON fails the test, so a CI step without it cannot pass by
/// skipping.
fn brain(script: &PathBuf) -> (Proc, String) {
    let python = std::env::var("FREEFALL_PYTHON")
        .expect("FREEFALL_WINDOWS_E2E=1 needs FREEFALL_PYTHON: a Python with the brain installed");
    let root = repo();
    let data = root.join(".scratch").join("fake-brain-windows");
    std::fs::create_dir_all(&data).unwrap();
    let mut child = Command::new(python)
        .arg(root.join("clients").join("scripts").join("fake_brain.py"))
        .args(["--provider", "fake:scripted", "--data-dir"])
        .arg(&data)
        .current_dir(&root)
        .env("FREEFALL_FAKE_SCRIPT_FILE", script)
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("GEMINI_API_KEY")
        .env_remove("OPENROUTER_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start the fake brain");
    let rx = lines(&mut child);
    let line = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("fake brain printed no port");
    let port = line
        .trim()
        .strip_prefix("PORT ")
        .unwrap_or_else(|| panic!("fake brain said {line:?}"))
        .to_string();
    (Proc(child), format!("ws://127.0.0.1:{port}/v1/session"))
}

struct Fixture {
    _proc: Proc,
    pid: u32,
    out: Receiver<String>,
}

fn fixture() -> Fixture {
    fixture_with(&[])
}

/// The fixture with arguments (`--at X Y`, `--topmost`).
fn fixture_with(args: &[String]) -> Fixture {
    let mut child = Command::new(env!("CARGO_BIN_EXE_freefall-fixture"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the fixture");
    let out = lines(&mut child);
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

/// The fixture's own instance, by pid (never another fixture on the same
/// desktop), once its window is on screen.
fn bound(fx: &Fixture) -> TargetBinding {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(start_time) = win::probe::start_time(fx.pid) {
            let target = TargetBinding {
                pid: fx.pid,
                start_time,
            };
            if top_window(target).is_some() {
                return target;
            }
        }
        assert!(Instant::now() < deadline, "the fixture's window never showed");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The target's topmost on-screen window and its rect `[x, y, w, h]`.
fn top_window(target: TargetBinding) -> Option<(HWND, [f64; 4])> {
    freefall_windows::winlist::paint_order(&win::probe::windows(), target)
        .last()
        .map(|(h, r)| (win::probe::hwnd(*h), *r))
}

/// Bring one of our own windows to the front, and say whether it is there.
/// Tests that send untagged or unbound input check this first, so their
/// keys can never go to a window the user has open.
fn to_front(h: HWND) -> bool {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    };
    for _ in 0..20 {
        // SAFETY: plain window calls; the input queues are detached again.
        unsafe {
            let front = GetForegroundWindow();
            if front == h {
                return true;
            }
            let theirs = GetWindowThreadProcessId(front, None);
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
    // SAFETY: a plain read.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == h }
}

/// Puts the pointer back where the user left it.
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
        // SAFETY: moves the pointer back; nothing else.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetCursorPos(self.0.x, self.0.y) };
    }
}

fn set_pointer(x: i32, y: i32) {
    // SAFETY: moves the pointer only.
    unsafe { windows::Win32::UI::WindowsAndMessaging::SetCursorPos(x, y) }.unwrap();
}

/// The brain's side of an in-memory session: the test plays the brain, so
/// commands go out in frame pixels exactly as a model would send them.
struct MemBrain(MemTransport);

impl MemBrain {
    fn say(&mut self, kind: &str, data: Value) {
        let env = json!({"type": kind, "id": "evt_b", "session": "s_1", "ts": 1.0, "data": data});
        self.0.send_text(env.to_string()).unwrap();
    }
    /// The next text event of `kind`; frames and other events are skipped.
    fn expect(&mut self, kind: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(Incoming::Text(t)) = self.0.recv(Duration::from_millis(100)).unwrap() {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == kind {
                    return v["data"].clone();
                }
            }
        }
        panic!("no {kind} from the client");
    }
}

fn mem_session(cfg: ClientConfig, b: Backends) -> (Client<MemTransport>, MemBrain) {
    let (client_end, brain_end) = mem_pair();
    let mut brain = MemBrain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "test"}));
    let mut c = Client::new(cfg, client_end, b);
    c.start(Duration::from_secs(2)).unwrap();
    brain.expect("session.create");
    (c, brain)
}

/// One command line against frame `seq`; its result.
fn command(c: &mut Client<MemTransport>, brain: &mut MemBrain, line: &str, seq: u64, mode: Mode) -> Value {
    brain.say(
        "computer.commands",
        json!({"cmds": [{"cmd_id": "c", "line": line, "frame_seq": seq, "mode": mode.as_str()}]}),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        c.pump(Duration::from_millis(100)).unwrap();
        if let Some(r) = c.results.pop() {
            return serde_json::to_value(r).unwrap();
        }
        assert!(Instant::now() < deadline, "no result for {line}: {:?}", c.log);
    }
}

/// The centre of the element titled `title` in the table that came with the
/// last frame, in that frame's pixels.
fn element_centre(brain: &mut MemBrain, title: &str) -> (i64, i64) {
    let table = brain.expect("ax.elements");
    let e = table["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["title"] == title)
        .unwrap_or_else(|| panic!("no {title:?} in {table}"))
        .clone();
    let n = |k: &str| e[k].as_i64().unwrap();
    (n("x") + n("w") / 2, n("y") + n("h") / 2)
}

/// The fixture's "Press me" button centre in virtual-screen pixels, from its
/// window's top-left (the layout in src/bin/fixture.rs, one border pixel).
fn button_centre(window: [f64; 4]) -> (f64, f64) {
    (window[0] + 1.0 + 100.0 + 70.0, window[1] + 1.0 + 110.0 + 17.0)
}

/// Records every tree the real backend returns.
struct RecordingAx {
    inner: Box<dyn Accessibility>,
    trees: Rc<RefCell<Vec<Vec<AxNode>>>>,
    reads: Rc<RefCell<Vec<TargetBinding>>>,
}

impl Accessibility for RecordingAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.reads.borrow_mut().push(target);
        let t = self.inner.tree(target, region, frame)?;
        self.trees.borrow_mut().push(t.clone());
        Ok(t)
    }
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        self.inner.act(target, element, action)
    }
}

/// Owner, width and height of one captured frame.
type FrameRecord = (Option<TargetBinding>, u32, u32);

/// Records the owner and size of every frame.
struct RecordingCapture {
    inner: Box<dyn Capture>,
    frames: Rc<RefCell<Vec<FrameRecord>>>,
}

impl Capture for RecordingCapture {
    fn refresh(&mut self) {
        self.inner.refresh();
    }
    fn active_display(&self) -> Option<u32> {
        self.inner.active_display()
    }
    fn displays(&self) -> Vec<DisplayInfo> {
        self.inner.displays()
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.inner.display_bounds(display)
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.inner.windows()
    }
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let f = self.inner.grab(display, plan)?;
        assert_eq!(&f.jpeg[..2], &[0xFF, 0xD8], "a JPEG");
        self.frames.borrow_mut().push((f.owner, f.width, f.height));
        Ok(f)
    }
}

fn values(nodes: &[AxNode], out: &mut Vec<String>) {
    for n in nodes {
        out.extend(n.value.clone());
        out.extend(n.title.clone());
        out.extend(n.label.clone());
        values(&n.children, out);
    }
}

#[test]
fn private_background_session_types_and_presses_through_ui_automation() {
    if !enabled() {
        return;
    }
    let script = repo().join(".scratch").join("windows-e2e-script.txt");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, "done \"nothing yet\"\n").unwrap();
    let (_brain, url) = brain(&script);
    win::init().unwrap();
    let fx = fixture();

    // By pid: another fixture on this desktop is never bound. By name
    // (`--private freefall-fixture`) finds one of them.
    let target = bound(&fx);
    assert!(win::find_target("freefall-fixture").is_ok());

    // A Background session: focus-stealing UIA actions are refused (#747);
    // typing (SetValue) and pressing (Invoke) still run.
    let mut b = win::backends(Some(target), true).unwrap();
    let trees = Rc::new(RefCell::new(Vec::new()));
    let reads = Rc::new(RefCell::new(Vec::new()));
    let frames = Rc::new(RefCell::new(Vec::new()));
    b.ax = Box::new(RecordingAx {
        inner: b.ax,
        trees: trees.clone(),
        reads: reads.clone(),
    });
    b.capture = Box::new(RecordingCapture {
        inner: b.capture,
        frames: frames.clone(),
    });

    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = Mode::Background;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: target,
        name: "freefall-fixture".into(),
    };
    assert_eq!(cfg.platform.as_deref(), Some("windows"));
    let t = WsTransport::connect(&url, Duration::from_secs(5)).unwrap();
    let mut c = Client::new(cfg, t, b);
    c.start(Duration::from_secs(10)).unwrap();
    assert!(c.capture_once().unwrap(), "first Private-mode frame: {:?}", c.log);

    // Number the elements exactly as the client did, then script the planner.
    let (owner, w, h) = *frames.borrow().last().unwrap();
    assert_eq!(owner, Some(target), "Private-mode frames come from the target only");
    let tree = trees.borrow().last().unwrap().clone();
    let (table, _) = privacy::element_table(&tree, target, [w, h]);
    let field = table
        .iter()
        .find(|e| e.role == "field")
        .unwrap_or_else(|| panic!("no field in {table:?}"));
    let button = table
        .iter()
        .find(|e| e.title.as_deref() == Some("Press me"))
        .unwrap_or_else(|| panic!("no button in {table:?}"));
    assert_eq!(
        table.iter().filter(|e| e.role == "field").count(),
        1,
        "the password field is never listed: {table:?}"
    );
    std::fs::write(
        &script,
        format!(
            "type #{} \"hello from freefall\"\npress #{}\ndone \"typed and pressed\"\n",
            field.n.unwrap(),
            button.n.unwrap()
        ),
    )
    .unwrap();

    c.send_text("fill in the name and press the button").unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut last = Instant::now();
    loop {
        assert!(
            Instant::now() < deadline,
            "task did not finish: {:?} {:?}",
            c.results,
            c.log
        );
        if let Some(BrainEvent::TaskUpdated(t)) = c.pump(Duration::from_millis(100)).unwrap()
            && t.state == "done"
        {
            break;
        }
        if last.elapsed() > Duration::from_millis(500) {
            c.capture_once().unwrap();
            last = Instant::now();
        }
    }
    let via: Vec<String> = c
        .results
        .iter()
        .map(|r| r.observed.as_ref().map(|o| o["via"].to_string()).unwrap_or_default())
        .collect();
    assert!(c.results.iter().all(|r| r.ok), "{:?}", c.results);
    assert!(via.iter().any(|v| v.contains("ax-value")), "{via:?}");
    assert!(via.iter().any(|v| v.contains("ax-press")), "{via:?}");
    let pressed = fx
        .out
        .recv_timeout(Duration::from_secs(5))
        .expect("the fixture saw no press");
    assert_eq!(pressed, "pressed name=hello from freefall");

    // Privacy: the secret never left the client, nothing else was read.
    let mut seen = Vec::new();
    for t in trees.borrow().iter() {
        values(t, &mut seen);
    }
    assert!(
        !seen.iter().any(|v| v.contains(SECRET)),
        "the password field was read: {seen:?}"
    );
    assert!(reads.borrow().iter().all(|r| *r == target));
    assert!(frames.borrow().iter().all(|(o, _, _)| *o == Some(target)));
}

#[test]
fn full_screen_capture_sends_the_primary_display() {
    if !enabled() {
        return;
    }
    // Each step is logged first, so a crash in native code names its call.
    eprintln!("capture e2e: backends");
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let bounds = b.capture.display_bounds(1).unwrap();
    eprintln!("capture e2e: display 1 is {bounds:?}, grabbing");
    let plan = privacy::plan_capture(&CaptureScope::FullScreen { display: 1 }, bounds, &[]).unwrap();
    let f = b.capture.grab(1, &plan).unwrap();
    eprintln!("capture e2e: frame {}x{}", f.width, f.height);
    assert_eq!(&f.jpeg[..2], &[0xFF, 0xD8]);
    assert_eq!(f.owner, None);
    assert!(f.width as f64 <= bounds[2] && f.width <= 1920 && f.height > 0);
}

#[test]
fn the_hooks_see_the_users_escape_twice_and_ignore_the_agents() {
    if !enabled() {
        return;
    }
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE,
    };
    // Esc goes to the window in front: make it the fixture's, never a
    // window the user has open (an Esc there could cancel their work).
    win::init().unwrap();
    let fx = fixture_with(&["--topmost".to_string()]);
    let (window, _) = top_window(bound(&fx)).unwrap();
    assert!(
        to_front(window),
        "the fixture could not come to the front; no key is sent"
    );
    let monitor = win::monitor::Monitor::start().unwrap();
    let esc = |extra: usize| {
        // SAFETY: a plain read.
        let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        assert_eq!(front, window, "another window came to the front; no key is sent");
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ESCAPE,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: extra,
                },
            },
        };
        let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
        // SAFETY: two initialized keyboard records.
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(50));
    };
    // The agent's own Esc (tagged) twice: ignored.
    esc(freefall_windows::keys::EXTRA_INFO);
    esc(freefall_windows::keys::EXTRA_INFO);
    std::thread::sleep(Duration::from_millis(200));
    let mut a = InputArbiter::new();
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(!decisions.is_empty(), "the hooks saw nothing");
    assert!(decisions.iter().all(|d| *d == Decision::Ignore), "{decisions:?}");
    // The same keys untagged (as if the user pressed them): Esc twice stops everything.
    esc(0);
    esc(0);
    std::thread::sleep(Duration::from_millis(200));
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(decisions.contains(&Decision::KillAll), "{decisions:?}");
}

/// Drive mode is not reachable from the binary yet (runner.rs refuses it);
/// this drives the real input backend directly on the runner's desktop.
#[test]
fn drive_holds_are_tracked_released_and_kept_on_the_target() {
    if !enabled() {
        return;
    }
    use freefall_client_core::plan::PlannedEvent;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    win::init().unwrap();
    let fx = fixture();
    // By pid: another fixture on this desktop is never bound.
    let target = bound(&fx);
    let mut b = win::backends(Some(target), false).unwrap();
    // Shift goes to the window in front: the fixture's.
    assert!(
        to_front(top_window(target).unwrap().0),
        "the fixture could not come to the front"
    );
    // SAFETY: reads key state only.
    let lshift_down = || unsafe { GetAsyncKeyState(0xA0) } < 0;

    // Full screen drive: hold shift, then a second post is not blocked by
    // the agent's own shift (the modifier guard leaves it out).
    let hold = [PlannedEvent::KeyDown { key: "shift".into() }];
    assert_eq!(b.input.post(&hold, Mode::Drive, None).unwrap(), "hid-events");
    assert!(lshift_down());
    assert_eq!(b.input.held(), ["shift"]);
    assert!(
        b.input
            .post(&[PlannedEvent::Sleep { ms: 1 }], Mode::Drive, None)
            .is_ok(),
        "own hold is not the user's"
    );
    // Esc twice, takeover and exit all go through release_all.
    assert_eq!(b.input.release_all().unwrap(), ["shift"]);
    assert!(!lshift_down(), "shift is up again");
    assert!(b.input.held().is_empty());

    // Private mode drive: a point far outside the fixture's window is refused
    // before anything is sent (the fixture sits at 120,120, 440x200).
    let away = [
        PlannedEvent::MouseMove { x: 5.0, y: 5.0 },
        PlannedEvent::MouseDown {
            button: freefall_client_core::lines::Button::Left,
        },
    ];
    assert!(
        b.input
            .post(&away, Mode::Drive, Some(target))
            .unwrap_err()
            .contains("off_target_window")
    );
    assert!(b.input.held().is_empty(), "nothing went down");
}

/// Freefall's overlay windows for a test, on a thread of their own with a
/// message loop: `(rect [x, y, w, h], click_through)` each, top-most, class
/// [`freefall_windows::OVERLAY_CLASS`]. Dropped: the thread ends and
/// Windows destroys them.
struct Overlays {
    thread: u32,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Overlays {
    fn show(specs: Vec<([i32; 4], bool)>) -> Overlays {
        use windows::Win32::Foundation::{COLORREF, LPARAM, LRESULT, WPARAM};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, LWA_ALPHA, MSG, RegisterClassW,
            SW_SHOWNOACTIVATE, SetLayeredWindowAttributes, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WNDCLASSW,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        };
        use windows::core::PCWSTR;

        extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            // SAFETY: default handling.
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        let (tx, rx) = channel();
        let join = std::thread::spawn(move || {
            // SAFETY: windows of this thread, pumped by its own loop.
            unsafe {
                let class: Vec<u16> = freefall_windows::OVERLAY_CLASS.encode_utf16().chain(Some(0)).collect();
                let instance = GetModuleHandleW(None).unwrap();
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(proc_),
                    hInstance: instance.into(),
                    lpszClassName: PCWSTR(class.as_ptr()),
                    ..Default::default()
                };
                RegisterClassW(&wc);
                for ([x, y, w, h], click_through) in specs {
                    let mut ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                    if click_through {
                        ex |= WS_EX_TRANSPARENT;
                    }
                    let hwnd = CreateWindowExW(
                        ex | WINDOW_EX_STYLE(0),
                        PCWSTR(class.as_ptr()),
                        PCWSTR::null(),
                        WS_POPUP,
                        x,
                        y,
                        w,
                        h,
                        None,
                        None,
                        Some(instance.into()),
                        None,
                    )
                    .unwrap();
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0x00FF_8800), 120, LWA_ALPHA);
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                tx.send(GetCurrentThreadId()).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });
        let thread = rx.recv_timeout(Duration::from_secs(5)).expect("overlays not shown");
        std::thread::sleep(Duration::from_millis(300));
        Overlays {
            thread,
            join: Some(join),
        }
    }
}

impl Drop for Overlays {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        // SAFETY: ends the overlay thread's loop; its windows go with it.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn pid_at(x: f64, y: f64, all_overlays: bool) -> u32 {
    win::probe::pid_of(win::probe::window_at(x as i32, y as i32, all_overlays))
}

/// Full screen follows the pointer: on every monitor (negative origins
/// included), the frame is that monitor's, at its size, and says so.
#[test]
fn full_screen_capture_follows_the_pointer_across_monitors() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let _back = PointerBack::save();
    let b = win::backends(None, false).unwrap();
    let displays = b.capture.displays();
    eprintln!("monitors: {displays:?}");
    let (mut c, mut brain) = mem_session(ClientConfig::new(CLIENT_NAME), b);
    // Every monitor, then back to the first: switching both ways.
    let order: Vec<&DisplayInfo> = displays.iter().chain(displays.first()).collect();
    for d in order {
        set_pointer(
            (d.origin[0] + d.width_pt / 2.0) as i32,
            (d.origin[1] + d.height_pt / 2.0) as i32,
        );
        let started = Instant::now();
        assert!(c.capture_once().unwrap(), "{:?}", c.log);
        let meta = brain.expect("media.frame.meta");
        eprintln!(
            "pointer on display {} at {:?}: frame {}x{} display {} scale {} in {:?}",
            d.id,
            d.origin,
            meta["width"],
            meta["height"],
            meta["display"],
            meta["scale"],
            started.elapsed()
        );
        assert_eq!(meta["display"], d.id, "{meta}");
        let width = meta["width"].as_f64().unwrap();
        assert_eq!(width, d.width_pt.min(1920.0), "{meta}");
        let height = meta["height"].as_f64().unwrap();
        assert!((height - d.height_pt * width / d.width_pt).abs() <= 1.0, "{meta}");
        assert_eq!(meta["scale"].as_f64().unwrap(), width / d.width_pt);
    }
}

/// The fixture on the last monitor (another one than the primary when there
/// is one): a click at the point the frame shows lands on its button, in
/// Private background, full-screen drive and Private drive.
#[test]
fn a_fixture_on_another_monitor_is_clicked_where_the_frame_shows_it() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let _back = PointerBack::save();
    let displays = win::backends(None, false).unwrap().capture.displays();
    let d = displays.last().unwrap().clone();
    let at = (d.origin[0] as i32 + 200, d.origin[1] as i32 + 200);
    eprintln!("fixture on display {} at {at:?}", d.id);
    let fx = fixture_with(&["--at".into(), at.0.to_string(), at.1.to_string(), "--topmost".into()]);
    let target = bound(&fx);
    let (_, rect) = top_window(target).unwrap();
    assert_eq!((rect[0] as i32, rect[1] as i32), at, "placed where asked: {rect:?}");
    let pressed = |how: &str| {
        let line = fx
            .out
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("{how}: the fixture saw no press"));
        assert!(line.starts_with("pressed"), "{how}: {line}");
    };
    let private = |mode| {
        let mut cfg = ClientConfig::new(CLIENT_NAME);
        cfg.mode = mode;
        cfg.drive_consent = mode == Mode::Drive;
        cfg.scope = CaptureScope::Private {
            display: d.id,
            binding: target,
            name: "freefall-fixture".into(),
        };
        cfg
    };

    // Private, background: the element's centre in the frame, posted.
    {
        let (mut c, mut brain) = mem_session(private(Mode::Background), win::backends(Some(target), true).unwrap());
        assert!(c.capture_once().unwrap(), "{:?}", c.log);
        let meta = brain.expect("media.frame.meta");
        assert_eq!(meta["display"], d.id);
        let (x, y) = element_centre(&mut brain, "Press me");
        let r = command(&mut c, &mut brain, &format!("click {x} {y}"), 1, Mode::Background);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["observed"]["via"], "pid-events", "{r}");
        pressed("private background");
    }

    // Full screen, drive: the pointer on that monitor, so the frame is that
    // monitor's; the button's pixel in it, clicked with SendInput.
    {
        set_pointer(
            (d.origin[0] + d.width_pt - 50.0) as i32,
            (d.origin[1] + d.height_pt - 50.0) as i32,
        );
        let mut cfg = ClientConfig::new(CLIENT_NAME);
        cfg.mode = Mode::Drive;
        cfg.drive_consent = true;
        let (mut c, mut brain) = mem_session(cfg, win::backends(None, false).unwrap());
        assert!(c.capture_once().unwrap(), "{:?}", c.log);
        let meta = brain.expect("media.frame.meta");
        assert_eq!(meta["display"], d.id, "{meta}");
        let scale = meta["scale"].as_f64().unwrap();
        let (bx, by) = button_centre(rect);
        let (x, y) = (((bx - d.origin[0]) * scale) as i64, ((by - d.origin[1]) * scale) as i64);
        let r = command(&mut c, &mut brain, &format!("click {x} {y}"), 1, Mode::Drive);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["observed"]["via"], "hid-events", "{r}");
        pressed("full screen drive");
    }

    // Private, drive: the element's centre, a real click on that monitor.
    {
        let (mut c, mut brain) = mem_session(private(Mode::Drive), win::backends(Some(target), false).unwrap());
        assert!(c.capture_once().unwrap(), "{:?}", c.log);
        brain.expect("media.frame.meta");
        let (x, y) = element_centre(&mut brain, "Press me");
        let r = command(&mut c, &mut brain, &format!("click {x} {y}"), 1, Mode::Drive);
        assert_eq!(r["ok"], true, "{r}");
        pressed("private drive");
    }
}

/// Freefall's own overlay over the target: a click-through one over the
/// whole fixture and a pill that takes clicks over its button. Window lists
/// leave them out; background mode acts through both; drive acts through the
/// click-through one and refuses under the pill, where a real click would
/// land on the pill.
#[test]
fn overlays_never_put_the_target_off_window() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let _back = PointerBack::save();
    let fx = fixture_with(&["--topmost".into()]);
    let target = bound(&fx);
    let (_, rect) = top_window(target).unwrap();
    let r = rect.map(|v| v as i32);
    let (bx, by) = button_centre(rect);
    let field = (rect[0] + 1.0 + 250.0, rect[1] + 1.0 + 25.0);
    let _overlays = Overlays::show(vec![
        ([r[0] - 20, r[1] - 20, r[2] + 40, r[3] + 40], true),
        ([bx as i32 - 40, by as i32 - 12, 80, 24], false),
    ]);
    let me = std::process::id();
    // What Windows itself answers, for the record.
    // SAFETY: plain reads.
    let raw = |x: f64, y: f64| unsafe {
        win::probe::pid_of(windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(
            windows::Win32::Foundation::POINT {
                x: x as i32,
                y: y as i32,
            },
        ))
    };
    eprintln!(
        "WindowFromPoint: field -> pid {} (fixture {}, overlay {me}), button -> pid {}",
        raw(field.0, field.1),
        fx.pid,
        raw(bx, by)
    );
    assert_eq!(pid_at(field.0, field.1, true), fx.pid);
    assert_eq!(
        pid_at(field.0, field.1, false),
        fx.pid,
        "drive: through the click-through overlay"
    );
    assert_eq!(pid_at(bx, by, true), fx.pid, "background: through the pill");
    assert_eq!(pid_at(bx, by, false), me, "drive: the pill would take the click");

    let b = win::backends(Some(target), true).unwrap();
    assert!(
        b.capture.windows().iter().all(|w| w.owner.pid != me),
        "overlays are never listed"
    );
    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = Mode::Background;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: target,
        name: "freefall-fixture".into(),
    };
    let (mut c, mut brain) = mem_session(cfg, b);
    assert!(c.capture_once().unwrap(), "{:?}", c.log);
    brain.expect("media.frame.meta");
    let (x, y) = element_centre(&mut brain, "Press me");
    let res = command(&mut c, &mut brain, &format!("click {x} {y}"), 1, Mode::Background);
    assert_eq!(res["ok"], true, "background click under the overlays: {res}");
    let line = fx.out.recv_timeout(Duration::from_secs(5)).expect("no press");
    assert!(line.starts_with("pressed"), "{line}");
    drop(c);

    // Drive, Private: the field through the click-through overlay is on
    // target; the button under the pill is not.
    let mut input = win::backends(Some(target), false).unwrap().input;
    let click = |x: f64, y: f64| {
        [
            PlannedEvent::MouseMove { x, y },
            PlannedEvent::MouseDown { button: Button::Left },
            PlannedEvent::MouseUp { button: Button::Left },
        ]
    };
    assert_eq!(
        input.post(&click(field.0, field.1), Mode::Drive, Some(target)),
        Ok("hid-events")
    );
    assert!(
        input
            .post(&click(bx, by), Mode::Drive, Some(target))
            .unwrap_err()
            .contains("off_target_window")
    );
    assert!(
        fx.out.recv_timeout(Duration::from_millis(500)).is_err(),
        "the pill kept the button from a press"
    );
}

/// Drive typing on this desktop's real layout: Cyrillic, an emoji and
/// punctuation as UTF-16 units (KEYEVENTF_UNICODE), one character per
/// SendInput call; single punctuation keys through VkKeyScanExW on the
/// layout of the window in front (a key that needs Shift there is refused,
/// never pressed as something else); and the user's Esc cutting a long line
/// short at the next character, then Esc twice stopping everything.
#[test]
fn drive_types_unicode_and_layout_keys_and_stops_on_the_users_escape() {
    if !enabled() {
        return;
    }
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VK_ESCAPE, VkKeyScanExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    win::init().unwrap();
    let _back = PointerBack::save();
    let fx = fixture_with(&["--topmost".into()]);
    let target = bound(&fx);
    let (window, rect) = top_window(target).unwrap();
    assert!(
        to_front(window),
        "the fixture could not come to the front; nothing is typed"
    );
    let monitor = win::monitor::Monitor::start().unwrap();
    let mut input = win::backends(Some(target), false).unwrap().input;
    let field = (rect[0] + 1.0 + 250.0, rect[1] + 1.0 + 25.0);
    let click = |x: f64, y: f64| {
        vec![
            PlannedEvent::MouseMove { x, y },
            PlannedEvent::MouseDown { button: Button::Left },
            PlannedEvent::MouseUp { button: Button::Left },
        ]
    };
    let press_button = |input: &mut Box<dyn freefall_client_core::backend::Input>| -> String {
        let (bx, by) = button_centre(rect);
        input.post(&click(bx, by), Mode::Drive, Some(target)).unwrap();
        fx.out.recv_timeout(Duration::from_secs(5)).expect("no press")
    };

    // Unicode, with the layout this desktop has (Russian first here).
    let text = "Привет, мир! ёЁ Hello; 100% (ok) \"q\" a/b 😀";
    input.post(&click(field.0, field.1), Mode::Drive, Some(target)).unwrap();
    let started = Instant::now();
    input
        .post(
            &[PlannedEvent::Unicode { text: text.into() }],
            Mode::Drive,
            Some(target),
        )
        .unwrap();
    eprintln!("typed {} characters in {:?}", text.chars().count(), started.elapsed());
    // Single keys by the front window's layout.
    // SAFETY: plain reads.
    let layout = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None)) };
    let mut expected = text.to_string();
    for c in [';', ',', '.', '/', '-', '=', '[', '\'', '\\', '`'] {
        let mut unit = [0u16; 1];
        c.encode_utf16(&mut unit);
        // SAFETY: a pure lookup.
        let scan = unsafe { VkKeyScanExW(unit[0], layout) };
        let key = c.to_string();
        let r = input.post(
            &[PlannedEvent::KeyDown { key: key.clone() }, PlannedEvent::KeyUp { key }],
            Mode::Drive,
            Some(target),
        );
        let plain = scan != -1 && (scan as u16 >> 8) & 0x07 == 0;
        eprintln!(
            "press {c:?}: layout {:#06x} scan {scan:#06x} -> {r:?}",
            layout.0 as usize
        );
        assert_eq!(r.is_ok(), plain, "{c:?}: {r:?}");
        if plain {
            expected.push(c);
        }
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(press_button(&mut input), format!("pressed name={expected}"));

    // A long line, and the user presses Esc while it types: the line stops
    // at the next character, and Esc twice stops everything.
    monitor.drain();
    input.post(&click(field.0, field.1), Mode::Drive, Some(target)).unwrap();
    let front_raw = window.0 as isize;
    let user_esc = std::thread::spawn(move || {
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ESCAPE,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0, // untagged: the user's
                },
            },
        };
        std::thread::sleep(Duration::from_millis(400));
        for _ in 0..2 {
            // Only ever into the fixture.
            // SAFETY: a plain read.
            if unsafe { GetForegroundWindow() }.0 as isize != front_raw {
                return false;
            }
            let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
            // SAFETY: two initialized keyboard records.
            unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
            std::thread::sleep(Duration::from_millis(60));
        }
        true
    });
    let long = "x".repeat(400);
    let started = Instant::now();
    let r = input.post(&[PlannedEvent::Unicode { text: long }], Mode::Drive, Some(target));
    let took = started.elapsed();
    assert!(user_esc.join().unwrap(), "the fixture left the front; no Esc was sent");
    eprintln!("long line: {r:?} after {took:?}");
    assert!(r.unwrap_err().starts_with("interrupted"), "the user's Esc stops typing");
    assert!(
        took < Duration::from_secs(3),
        "stopped within a character, not after 400: {took:?}"
    );
    std::thread::sleep(Duration::from_millis(200));
    let mut a = InputArbiter::new();
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(decisions.contains(&Decision::KillAll), "{decisions:?}");
    let line = press_button(&mut input);
    let typed = line.trim_start_matches("pressed name=").matches('x').count();
    eprintln!("typed {typed} of 400 before the stop");
    assert!(typed > 0 && typed < 400, "{typed}");
}

/// Background mode on a real desktop: the fixture is not in front and the
/// pointer never moves; a posted click puts the caret in the Name field,
/// typed text goes as WM_CHAR units to it (Cyrillic and an emoji included),
/// and a posted click presses the button.
#[test]
fn background_types_unicode_without_the_pointer_or_focus() {
    if !enabled() {
        return;
    }
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow};
    win::init().unwrap();
    let fx = fixture_with(&["--topmost".into()]);
    let target = bound(&fx);
    let (window, rect) = top_window(target).unwrap();
    // Another window of the test's in front, beside the target.
    let other = fixture_with(&["--topmost".into(), "--at".into(), "700".into(), "120".into()]);
    let (other_window, _) = top_window(bound(&other)).unwrap();
    assert!(to_front(other_window), "the other fixture could not come to the front");
    let mut input = win::backends(Some(target), true).unwrap().input;
    let mut before = windows::Win32::Foundation::POINT::default();
    // SAFETY: plain reads.
    let front = unsafe {
        let _ = GetCursorPos(&mut before);
        GetForegroundWindow()
    };
    assert_ne!(front, window, "the target is in the background");
    let click = |x: f64, y: f64| {
        vec![
            PlannedEvent::MouseMove { x, y },
            PlannedEvent::MouseDown { button: Button::Left },
            PlannedEvent::MouseUp { button: Button::Left },
        ]
    };
    let text = "Привет, hello 😀";
    let field = (rect[0] + 1.0 + 250.0, rect[1] + 1.0 + 25.0);
    assert_eq!(
        input.post(&click(field.0, field.1), Mode::Background, Some(target)),
        Ok("pid-events")
    );
    assert_eq!(
        input.post(
            &[PlannedEvent::Unicode { text: text.into() }],
            Mode::Background,
            Some(target)
        ),
        Ok("pid-events")
    );
    let (bx, by) = button_centre(rect);
    assert_eq!(
        input.post(&click(bx, by), Mode::Background, Some(target)),
        Ok("pid-events")
    );
    let line = fx.out.recv_timeout(Duration::from_secs(5)).expect("no press");
    assert_eq!(line, format!("pressed name={text}"));
    let mut after = windows::Win32::Foundation::POINT::default();
    // SAFETY: plain reads.
    let front_after = unsafe {
        let _ = GetCursorPos(&mut after);
        GetForegroundWindow()
    };
    assert_eq!((before.x, before.y), (after.x, after.y), "the pointer never moved");
    assert_eq!(front, front_after, "the window in front stayed in front");
}
