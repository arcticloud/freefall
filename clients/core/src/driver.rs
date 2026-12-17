//! The session on its own thread, for a long-lived GUI client.
//!
//! The OS backends are not `Send` (UI Automation lives in the COM apartment
//! of the thread that created it), so the [`Client`] is built and lives on
//! one session thread for the whole run. The UI talks to it through two
//! channels: [`Inbound`] requests in, [`SessionEvent`]s out. After pushing
//! events the thread calls the optional waker, so the UI thread can drain
//! them without polling.
//!
//! The loop: drain requests, poll the user-input monitor, pump the brain for
//! at most 20 ms, send a frame every second while a task runs or Live is on,
//! and a `client.state` every half second when it changed. When the brain
//! goes away it reconnects with backoff and says so with `Disconnected`
//! and `Connecting`; the macOS app restarts its session the same way.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::backend::Backends;
use crate::privacy::TargetBinding;
use crate::protocol::Point;
use crate::session::{Client, ClientConfig, LineHook, OwnerAuth, SessionEvent, TaskOp, UserMonitor};
use crate::transport::{Transport, WsTransport, loopback_addr};

/// What the UI asks of the session.
#[derive(Debug, Clone, PartialEq)]
pub enum Inbound {
    /// A typed request (`replay`: from History, started as a model task).
    Ask {
        text: String,
        replay: bool,
    },
    /// One microphone chunk, PCM16 24 kHz mono.
    Audio(Vec<u8>),
    /// Push to talk released; `pointer` in global points.
    AudioEnd {
        pointer: Option<Point>,
    },
    LiveStart {
        provider: Option<String>,
        speak: bool,
    },
    LiveStop,
    /// The user's answer to a `ConfirmAsk`. The UI drops synthetic clicks
    /// before they get here.
    Confirm {
        id: String,
        ok: bool,
    },
    /// The Stop button: like Esc twice.
    Stop,
    /// Clear a stop without a new request.
    Resume,
    /// Planner memory. The driver sends it again after every reconnect.
    Memory(String),
    InsertAnswer(String),
    Task {
        op: TaskOp,
        task_id: Value,
    },
    /// Where the pointer is and which app instance is frontmost. The driver
    /// keeps the latest and reports it in `client.state` when it changes.
    ClientState {
        pointer: Point,
        frontmost: Option<TargetBinding>,
    },
    Shutdown,
}

/// Called after events were pushed; wakes the UI thread.
pub type Waker = Arc<dyn Fn() + Send + Sync>;
/// Makes the owner proof of one connection, called after the socket opened
/// and before anything is sent. Err: the listener is not the brain the app
/// started (S5); nothing goes to it and the driver tries again later.
pub type OwnerSource = Box<dyn FnMut() -> Result<OwnerAuth, String> + Send>;
/// Plays PCM16 24 kHz mono on the session thread.
pub type VoicePlayer = Box<dyn FnMut(&[u8]) + Send>;

pub struct DriverOptions {
    /// A fresh owner proof for every connection (the brain accepts a nonce
    /// once). None: no owner proof (a brain the app did not start).
    pub owner: Option<OwnerSource>,
    /// Plays the Live model's voice; called on the session thread.
    pub voice: Option<VoicePlayer>,
    pub waker: Option<Waker>,
    /// How long the brain has to answer `session.create`.
    pub create_timeout: Duration,
    /// First wait before a reconnect; it doubles up to `retry_max`.
    pub retry_first: Duration,
    pub retry_max: Duration,
    /// Lines the client handles itself (drawing); runs on the session thread.
    pub line_hook: Option<LineHook>,
}

impl Default for DriverOptions {
    fn default() -> Self {
        DriverOptions {
            owner: None,
            voice: None,
            line_hook: None,
            waker: None,
            create_timeout: Duration::from_secs(10),
            retry_first: Duration::from_millis(500),
            retry_max: Duration::from_secs(5),
        }
    }
}

/// The UI's end of a running session.
pub struct SessionHandle {
    pub tx: Sender<Inbound>,
    pub rx: Receiver<SessionEvent>,
    join: Option<JoinHandle<()>>,
}

impl SessionHandle {
    /// False when the session thread is gone.
    pub fn send(&self, msg: Inbound) -> bool {
        self.tx.send(msg).is_ok()
    }

    /// Every event that arrived since the last call, without waiting.
    pub fn drain(&self) -> Vec<SessionEvent> {
        self.rx.try_iter().collect()
    }

    /// Stop the session and wait for its thread (held input is released
    /// there, by the client's Drop). A connection still waiting for
    /// `session.created` finishes waiting first (`create_timeout`); drop
    /// the handle instead to leave without waiting.
    pub fn shutdown(mut self) {
        let _ = self.tx.send(Inbound::Shutdown);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Dropping the handle ends the session without waiting for it.
impl Drop for SessionHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(Inbound::Shutdown);
    }
}

/// Start a session with the brain at `url` (loopback `ws://` only) on its
/// own thread. `make_backends` runs on that thread first (initialize COM
/// there), then `make_monitor`; a monitor that fails is reported and the
/// session runs without takeover detection, as on macOS outside Drive.
pub fn spawn_session<B, M>(
    cfg: ClientConfig,
    url: &str,
    make_backends: B,
    make_monitor: M,
    opts: DriverOptions,
) -> Result<SessionHandle, String>
where
    B: FnOnce() -> Result<Backends, String> + Send + 'static,
    M: FnOnce() -> Result<UserMonitor, String> + Send + 'static,
{
    loopback_addr(url)?;
    let url = url.to_string();
    let connect = move || WsTransport::connect(&url, Duration::from_secs(5));
    spawn_session_with(cfg, connect, make_backends, make_monitor, opts)
}

/// [`spawn_session`] over any transport: `connect` opens a fresh one for
/// every (re)connection. Tests pass in-memory pairs.
pub fn spawn_session_with<T, C, B, M>(
    cfg: ClientConfig,
    connect: C,
    make_backends: B,
    make_monitor: M,
    opts: DriverOptions,
) -> Result<SessionHandle, String>
where
    T: Transport + 'static,
    C: FnMut() -> Result<T, String> + Send + 'static,
    B: FnOnce() -> Result<Backends, String> + Send + 'static,
    M: FnOnce() -> Result<UserMonitor, String> + Send + 'static,
{
    let (tx, inbound) = channel();
    let (events, rx) = channel();
    let out = Out {
        tx: events,
        waker: opts.waker.clone(),
    };
    let join = std::thread::Builder::new()
        .name("freefall-session".into())
        .spawn(move || {
            run(cfg, connect, make_backends, make_monitor, opts, inbound, out.clone());
            out.send(SessionEvent::Closed);
        })
        .map_err(|e| format!("cannot start the session thread: {e}"))?;
    Ok(SessionHandle {
        tx,
        rx,
        join: Some(join),
    })
}

/// The event channel and the waker, cloned into the client's sink.
#[derive(Clone)]
struct Out {
    tx: Sender<SessionEvent>,
    waker: Option<Waker>,
}

impl Out {
    fn send(&self, e: SessionEvent) {
        if self.tx.send(e).is_ok()
            && let Some(w) = &self.waker
        {
            w();
        }
    }
}

const PUMP: Duration = Duration::from_millis(20);
const FRAME_EVERY: Duration = Duration::from_secs(1);
const STATE_EVERY: Duration = Duration::from_millis(500);
/// How long a request waits for a frame that is held (N1), and how often it
/// asks again meanwhile.
const FRESH_WAIT: Duration = Duration::from_millis(2500);
const FRESH_RETRY: Duration = Duration::from_millis(300);

/// Why the connected loop ended.
enum Exit {
    Shutdown,
    Lost(String),
}

/// What the driver keeps across connections.
#[derive(Default)]
struct Kept {
    pointer: Option<Point>,
    frontmost: Option<TargetBinding>,
    memory: Option<String>,
    /// Push to talk now (N1).
    talk: Talk,
}

/// One push-to-talk utterance. A frame taken at its start lets its sound
/// stream to the brain (which transcribes early); without one the sound is
/// kept here and goes out only after a frame at the end, or not at all.
#[derive(Default)]
struct Talk {
    started: bool,
    framed: bool,
    kept: Vec<Vec<u8>>,
}

fn run<T, C, B, M>(
    cfg: ClientConfig,
    mut connect: C,
    make_backends: B,
    make_monitor: M,
    mut opts: DriverOptions,
    inbound: Receiver<Inbound>,
    out: Out,
) where
    T: Transport + 'static,
    C: FnMut() -> Result<T, String>,
    B: FnOnce() -> Result<Backends, String>,
    M: FnOnce() -> Result<UserMonitor, String>,
{
    let backends = match make_backends() {
        Ok(b) => b,
        Err(message) => {
            out.send(SessionEvent::Error {
                code: "backends".into(),
                message,
            });
            return;
        }
    };
    let monitor = match make_monitor() {
        Ok(m) => Some(m),
        Err(message) => {
            out.send(SessionEvent::Error {
                code: "monitor".into(),
                message: format!("takeover detection is off: {message}"),
            });
            None
        }
    };
    let mut parts = Some((backends, monitor));
    let mut client: Option<Client<T>> = None;
    let mut kept = Kept::default();
    let mut attempt: u32 = 0;
    loop {
        attempt = attempt.saturating_add(1);
        out.send(SessionEvent::Connecting { attempt });
        let reason = match open(&cfg, &mut connect, &mut parts, &mut client, &mut opts, &out) {
            Ok(c) => {
                attempt = 0;
                match serve(c, &inbound, &mut kept, &out) {
                    Exit::Shutdown => break,
                    Exit::Lost(why) => why,
                }
            }
            Err(why) => why,
        };
        if let Some(c) = client.as_mut() {
            c.link_lost();
        }
        let shift = attempt.saturating_sub(1).min(16);
        let wait = opts.retry_first.saturating_mul(1 << shift).min(opts.retry_max);
        out.send(SessionEvent::Disconnected {
            reason,
            retry_in: Some(wait),
        });
        if offline(wait, &inbound, client.as_mut(), &mut kept, &out) {
            break;
        }
    }
    // Shutdown: the client's Drop lets go of anything held.
    drop(client);
}

/// Connect, build the client on the first success, and start the session.
fn open<'a, T, C>(
    cfg: &ClientConfig,
    connect: &mut C,
    parts: &mut Option<(Backends, Option<UserMonitor>)>,
    client: &'a mut Option<Client<T>>,
    opts: &mut DriverOptions,
    out: &Out,
) -> Result<&'a mut Client<T>, String>
where
    T: Transport,
    C: FnMut() -> Result<T, String>,
{
    let mut t = connect()?;
    // Asked once the socket is open (S5); a listener that is refused is
    // hung up on at once, with nothing written to it.
    let owner = match opts.owner.as_mut().map(|o| o()) {
        Some(Err(e)) => {
            t.close();
            return Err(e);
        }
        Some(Ok(o)) => Some(o),
        None => None,
    };
    let c = match client {
        Some(c) => {
            c.replace_transport(t);
            c
        }
        None => {
            let (backends, monitor) = parts.take().ok_or("the session lost its backends")?;
            let mut c = Client::new(cfg.clone(), t, backends);
            if let Some(m) = monitor {
                c.set_user_monitor(m);
            }
            let sink = out.clone();
            c.set_event_sink(Box::new(move |e| sink.send(e)));
            if let Some(voice) = opts.voice.take() {
                c.set_voice_sink(voice);
            }
            if let Some(hook) = opts.line_hook.take() {
                c.set_line_hook(hook);
            }
            client.insert(c)
        }
    };
    if owner.is_some() {
        c.cfg.owner = owner;
    }
    c.start(opts.create_timeout)?;
    Ok(c)
}

/// The connected loop.
fn serve<T: Transport>(c: &mut Client<T>, inbound: &Receiver<Inbound>, kept: &mut Kept, out: &Out) -> Exit {
    if let Some(text) = kept.memory.clone()
        && let Err(e) = c.set_memory(&text)
    {
        return Exit::Lost(e);
    }
    let mut last_frame: Option<Instant> = None;
    let mut last_state = Instant::now();
    loop {
        loop {
            let msg = match inbound.try_recv() {
                Ok(m) => m,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Exit::Shutdown,
            };
            if msg == Inbound::Shutdown {
                return Exit::Shutdown;
            }
            let result = request(c, msg, kept, out, &mut last_frame);
            if let Err(e) = check(c, result, "client", out) {
                return e;
            }
        }
        let polled = c.poll_user().map(drop);
        if let Err(e) = check(c, polled, "client", out) {
            return e;
        }
        let pumped = c.pump(PUMP).map(drop);
        if let Err(e) = check(c, pumped, "brain", out) {
            return e;
        }
        if (c.task_running() || c.live_on()) && last_frame.is_none_or(|t| t.elapsed() >= FRAME_EVERY) {
            let captured = c.capture_once().map(drop);
            last_frame = Some(Instant::now());
            if let Err(e) = quiet(c, captured, out) {
                return e;
            }
        }
        if last_state.elapsed() >= STATE_EVERY {
            last_state = Instant::now();
            // Only on change, and the pointer only coarsely, to keep traffic
            // low (as on macOS). Without a UI report the session reads the
            // pointer and the app in front from the capture backend.
            let ui = kept.pointer.map(|p| (p, kept.frontmost));
            let sent = c.report_state(ui).map(drop);
            if let Err(e) = check(c, sent, "client", out) {
                return e;
            }
        }
    }
}

/// One UI request while connected.
fn request<T: Transport>(
    c: &mut Client<T>,
    msg: Inbound,
    kept: &mut Kept,
    out: &Out,
    last_frame: &mut Option<Instant>,
) -> Result<(), String> {
    // A request about the screen gets a fresh frame first, so the planner
    // never starts from a stale one (N1): a held frame is asked for again for
    // a moment; without one the request is not sent and the user hears why.
    // None: a frame went out; Some: why none did.
    let mut try_fresh = |c: &mut Client<T>, wait: Duration| -> Result<Option<String>, String> {
        let started = Instant::now();
        loop {
            let captured = c.capture_once();
            *last_frame = Some(Instant::now());
            match captured {
                Ok(true) => return Ok(None),
                Err(e) if c.link_broken() => return Err(e),
                Err(e) if started.elapsed() + FRESH_RETRY < wait => {
                    out.send(SessionEvent::Log(format!("no frame yet: {e}")));
                    std::thread::sleep(FRESH_RETRY);
                }
                Err(e) => return Ok(Some(e)),
                Ok(false) => return Ok(Some("nothing on screen may be shown in this mode".into())),
            }
        }
    };
    let refuse = |why: String| {
        out.send(SessionEvent::Error {
            code: "no_frame".into(),
            message: format!("Not sent: Heffy has no current picture of the screen ({why})."),
        });
    };
    let mut fresh = |c: &mut Client<T>| -> Result<bool, String> {
        let why = try_fresh(c, FRESH_WAIT)?;
        Ok(why.map(refuse).is_none())
    };
    match msg {
        Inbound::Ask { text, replay } => {
            c.resume();
            if !fresh(c)? {
                Ok(())
            } else if replay {
                c.send_replay(&text)
            } else {
                c.send_text(&text)
            }
        }
        Inbound::Audio(pcm) if c.live_on() => c.send_audio(&pcm),
        Inbound::Audio(pcm) => {
            if !std::mem::replace(&mut kept.talk.started, true) {
                kept.talk.framed = try_fresh(c, Duration::ZERO)?.is_none();
            }
            if kept.talk.framed {
                c.send_audio(&pcm)
            } else {
                kept.talk.kept.push(pcm);
                Ok(())
            }
        }
        Inbound::AudioEnd { pointer } => {
            c.resume();
            let talk = std::mem::take(&mut kept.talk);
            match try_fresh(c, FRESH_WAIT)? {
                None => {}
                // Its sound already went out after the frame of its start:
                // that frame stands.
                Some(why) if talk.framed => out.send(SessionEvent::Log(format!("no frame at the end: {why}"))),
                Some(why) => {
                    refuse(why);
                    return Ok(());
                }
            }
            for pcm in talk.kept {
                c.send_audio(&pcm)?;
            }
            c.end_audio(pointer)
        }
        Inbound::LiveStart { provider, speak } => {
            c.resume();
            kept.talk = Talk::default(); // the brain drops a recording when Live starts
            if !fresh(c)? {
                return Ok(());
            }
            c.start_live(provider, speak)
        }
        Inbound::LiveStop => c.stop_live(),
        Inbound::Confirm { id, ok } => c.answer_confirm(&id, ok).map(drop),
        Inbound::Stop => c.user_stop(),
        Inbound::Resume => {
            c.resume();
            Ok(())
        }
        Inbound::Memory(text) => {
            kept.memory = Some(text.clone());
            c.set_memory(&text)
        }
        Inbound::InsertAnswer(text) => {
            if !c.insert_answer(&text)? {
                out.send(SessionEvent::Log("nothing to insert".into()));
            }
            Ok(())
        }
        Inbound::Task { op, task_id } => c.task_action(op, &task_id),
        Inbound::ClientState { pointer, frontmost } => {
            kept.pointer = Some(pointer);
            kept.frontmost = frontmost;
            Ok(())
        }
        Inbound::Shutdown => Ok(()),
    }
}

/// A lost link ends the loop; any other error is reported and the session goes on.
fn check<T: Transport>(c: &Client<T>, r: Result<(), String>, code: &str, out: &Out) -> Result<(), Exit> {
    match r {
        Ok(()) => Ok(()),
        Err(e) if c.link_broken() => Err(Exit::Lost(e)),
        Err(message) => {
            out.send(SessionEvent::Error {
                code: code.into(),
                message,
            });
            Ok(())
        }
    }
}

/// Like [`check`], but a failed heartbeat frame is only a log line (it can
/// repeat every second while the screen is locked).
fn quiet<T: Transport>(c: &Client<T>, r: Result<(), String>, out: &Out) -> Result<(), Exit> {
    match r {
        Err(e) if !c.link_broken() => {
            out.send(SessionEvent::Log(format!("no frame: {e}")));
            Ok(())
        }
        other => check(c, other, "client", out),
    }
}

/// Wait `wait` before the next connection, answering the UI meanwhile.
/// True on shutdown.
fn offline<T: Transport>(
    wait: Duration,
    inbound: &Receiver<Inbound>,
    mut client: Option<&mut Client<T>>,
    kept: &mut Kept,
    out: &Out,
) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let msg = match inbound.recv_timeout(left) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => return false,
            Err(RecvTimeoutError::Disconnected) => return true,
        };
        match msg {
            Inbound::Shutdown => return true,
            // Microphone chunks of an utterance the brain cannot hear.
            Inbound::Audio(_) | Inbound::LiveStop | Inbound::Confirm { .. } => {}
            Inbound::ClientState { pointer, frontmost } => {
                kept.pointer = Some(pointer);
                kept.frontmost = frontmost;
            }
            Inbound::Memory(text) => kept.memory = Some(text),
            Inbound::Resume => {
                if let Some(c) = client.as_deref_mut() {
                    c.resume();
                }
            }
            Inbound::Stop => {
                if let Some(c) = client.as_deref_mut() {
                    let _ = c.user_stop(); // nothing to tell the brain; this stops locally
                }
            }
            Inbound::AudioEnd { .. } => {
                kept.talk = Talk::default();
                out.send(SessionEvent::Error {
                    code: "offline".into(),
                    message: "Not connected to the brain yet. Try again in a moment.".into(),
                });
            }
            Inbound::Ask { .. } | Inbound::LiveStart { .. } | Inbound::InsertAnswer(_) | Inbound::Task { .. } => out
                .send(SessionEvent::Error {
                    code: "offline".into(),
                    message: "Not connected to the brain yet. Try again in a moment.".into(),
                }),
        }
    }
}
