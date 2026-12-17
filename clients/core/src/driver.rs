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
use crate::protocol::{Point, Sound, WakeSensitivity, WakeStart};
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
    /// Listen for the assistant's name (`wake.start`). The driver sends it
    /// again after every reconnect until [`Inbound::WakeStop`]. While it is
    /// on, [`Inbound::Audio`] is the wake listening stream: the UI stops it
    /// (or sends `WakeStop`) while push to talk is held.
    WakeStart {
        words: Vec<String>,
        sensitivity: WakeSensitivity,
    },
    WakeStop,
    /// After `wake.ended {heard: true}`: was this computer playing sound
    /// while the name and the request were heard (`wake.sound`, S17).
    WakeSound(Sound),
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
/// Makes the owner proof of one connection.
pub type OwnerSource = Box<dyn FnMut() -> OwnerAuth + Send>;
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
/// After the last command (an MCP client's `act` runs outside a task), the
/// state goes on this long, past the session's focus settle (S11d).
pub const ACT_STATE: Duration = Duration::from_secs(5);

/// `client.state` (and with it the focused element of the app in front) is
/// read only while a task or Live runs, or just after a command ran; the
/// user's own asks report it once more (S11d).
pub fn reports_state(task: bool, live: bool, last_cmd: Option<Instant>, now: Instant) -> bool {
    task || live || last_cmd.is_some_and(|t| now.saturating_duration_since(t) < ACT_STATE)
}
/// Every grab failed this long: the brain is told frames are held (S8).
pub const HOLD_AFTER: Duration = Duration::from_secs(2);
/// Still held this long after that: the task stops and says why (S8).
pub const HOLD_STOP_AFTER: Duration = Duration::from_secs(20);
/// The longest hold reason sent (protocol: maxLength 200).
const MAX_HOLD_REASON: usize = 200;

/// What a grab's outcome changes about the frame hold.
#[derive(Clone, Debug, PartialEq)]
pub enum HoldStep {
    Nothing,
    /// Held for [`HOLD_AFTER`]: why, and the session time the hold began.
    Held(String, f64),
    /// A frame went out again.
    Cleared,
    /// Held [`HOLD_STOP_AFTER`] past that: stop the task, saying why.
    Stop(String),
}

/// Failed grabs in a row (S8): Windows used to drop them as one log line,
/// and the agent kept acting on the last frame it had.
#[derive(Debug, Default)]
pub struct HoldWatch {
    /// First failure of this run: when, session time, the latest reason.
    since: Option<(Instant, f64, String)>,
    reported: bool,
    stopped: bool,
}

impl HoldWatch {
    /// A grab at `now` (session time `t`): Ok when a frame went out, Err
    /// with why when none could.
    pub fn grab(&mut self, outcome: Result<(), String>, now: Instant, t: f64) -> HoldStep {
        match outcome {
            Ok(()) => {
                let was = self.reported;
                *self = HoldWatch::default();
                if was { HoldStep::Cleared } else { HoldStep::Nothing }
            }
            Err(why) => {
                let why: String = why.chars().take(MAX_HOLD_REASON).collect();
                let (first, at) = match &mut self.since {
                    Some((first, at, reason)) => {
                        *reason = why.clone();
                        (*first, *at)
                    }
                    None => {
                        self.since = Some((now, t, why.clone()));
                        (now, t)
                    }
                };
                let held = now.saturating_duration_since(first);
                if !self.reported && held >= HOLD_AFTER {
                    self.reported = true;
                    return HoldStep::Held(why, at);
                }
                if self.reported && !self.stopped && held >= HOLD_AFTER + HOLD_STOP_AFTER {
                    self.stopped = true;
                    return HoldStep::Stop(why);
                }
                HoldStep::Nothing
            }
        }
    }

    /// The task ended or was stopped: no hold to report any more.
    pub fn reset(&mut self) -> HoldStep {
        let was = self.reported;
        *self = HoldWatch::default();
        if was { HoldStep::Cleared } else { HoldStep::Nothing }
    }
}

/// Act on a hold step: tell the brain (client.state), the app, and stop
/// the task when it has waited long enough.
fn on_hold<T: Transport>(c: &mut Client<T>, step: HoldStep, out: &Out) -> Result<(), String> {
    match step {
        HoldStep::Nothing => Ok(()),
        HoldStep::Held(why, since) => {
            c.frames_held = Some((why.clone(), since));
            out.send(SessionEvent::FramesHeld(Some(why)));
            c.report_state(None).map(drop)
        }
        HoldStep::Cleared => {
            c.frames_held = None;
            out.send(SessionEvent::FramesHeld(None));
            c.report_state(None).map(drop)
        }
        HoldStep::Stop(why) => {
            out.send(SessionEvent::Error {
                code: "frames_held".into(),
                message: format!(
                    "Stopped: no screenshot could be taken safely for {} s ({why}). The agent does not act on an old one.",
                    (HOLD_AFTER + HOLD_STOP_AFTER).as_secs()
                ),
            });
            c.user_stop()
        }
    }
}

/// The outcome of `capture_once` for the hold watch: a frame went out, or
/// why not. Nothing when no grab was tried (stopped).
fn grab_outcome<T: Transport>(c: &Client<T>, r: &Result<bool, String>) -> Option<Result<(), String>> {
    match r {
        Ok(true) => Some(Ok(())),
        Ok(false) if c.stopped() => None,
        Ok(false) => Some(Err("no frame could be taken safely".into())),
        Err(e) => Some(Err(e.clone())),
    }
}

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
    hold: HoldWatch,
    wake: Option<WakeStart>,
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
    let t = connect()?;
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
    if let Some(owner) = opts.owner.as_mut() {
        c.cfg.owner = Some(owner());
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
    if let Some(w) = kept.wake.clone()
        && let Err(e) = c.start_wake(&w)
    {
        return Exit::Lost(e);
    }
    let mut last_frame: Option<Instant> = None;
    let mut last_state = Instant::now();
    let mut last_cmd: Option<Instant> = None;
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
        let pumped = c.pump(PUMP);
        // A request said after the wake word ended on the brain's side: like
        // the end of push to talk, it gets a fresh frame (the brain is now
        // transcribing it), so the planner never starts from a stale one.
        // Only one this client listened for counts, and it never clears the
        // person's stop: the app resumes when the request passed S17's rule
        // (a silent report or a real yes), S19.
        let wake_request = c.take_wake_request();
        if let Err(e) = check(c, pumped.map(drop), "brain", out) {
            return e;
        }
        if c.busy() {
            last_cmd = Some(Instant::now());
        }
        if wake_request {
            let captured = c.capture_once().map(drop);
            last_frame = Some(Instant::now());
            if let Err(e) = quiet(c, captured, out) {
                return e;
            }
        }
        if (c.task_running() || c.live_on()) && last_frame.is_none_or(|t| t.elapsed() >= FRAME_EVERY) {
            let captured = c.capture_once();
            last_frame = Some(Instant::now());
            let step = match grab_outcome(c, &captured) {
                Some(o) if !c.link_broken() => kept.hold.grab(o, Instant::now(), c.now()),
                _ => HoldStep::Nothing,
            };
            if let Err(e) = quiet(c, captured.map(drop), out) {
                return e;
            }
            let held = on_hold(c, step, out);
            if let Err(e) = check(c, held, "client", out) {
                return e;
            }
        } else if !(c.task_running() || c.live_on()) {
            let step = kept.hold.reset();
            let cleared = on_hold(c, step, out);
            if let Err(e) = check(c, cleared, "client", out) {
                return e;
            }
        }
        if last_state.elapsed() >= STATE_EVERY
            && reports_state(c.task_running(), c.live_on(), last_cmd, Instant::now())
        {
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
    // never starts from a stale one.
    let hold = &mut kept.hold;
    let ui = kept.pointer.map(|p| (p, kept.frontmost));
    let mut fresh = |c: &mut Client<T>| -> Result<(), String> {
        // The user asks now: where they point and what has focus, once
        // (idle, nothing else reads it: S11d).
        c.report_state(ui)?;
        let captured = c.capture_once();
        *last_frame = Some(Instant::now());
        if let Some(o) = grab_outcome(c, &captured).filter(|_| !c.link_broken()) {
            let step = hold.grab(o, Instant::now(), c.now());
            on_hold(c, step, out)?;
        }
        match captured.map(drop) {
            Err(e) if !c.link_broken() => {
                out.send(SessionEvent::Log(format!("no frame: {e}")));
                Ok(())
            }
            other => other,
        }
    };
    match msg {
        Inbound::Ask { text, replay } => {
            c.resume();
            fresh(c)?;
            if replay {
                c.send_replay(&text)
            } else {
                c.send_text(&text)
            }
        }
        Inbound::Audio(pcm) => c.send_audio(&pcm),
        Inbound::AudioEnd { pointer } => {
            c.resume();
            fresh(c)?;
            c.end_audio(pointer)
        }
        Inbound::LiveStart { provider, speak } => {
            c.resume();
            fresh(c)?;
            c.start_live(provider, speak)
        }
        Inbound::LiveStop => c.stop_live(),
        Inbound::WakeStart { words, sensitivity } => {
            let w = WakeStart {
                words,
                sensitivity: Some(sensitivity),
            };
            kept.wake = Some(w.clone());
            c.start_wake(&w)
        }
        Inbound::WakeStop => {
            kept.wake = None;
            c.stop_wake()
        }
        Inbound::WakeSound(sound) => c.send_wake_sound(sound),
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
            // A sound report for a request the lost brain will not start.
            Inbound::Audio(_) | Inbound::LiveStop | Inbound::Confirm { .. } | Inbound::WakeSound(_) => {}
            Inbound::ClientState { pointer, frontmost } => {
                kept.pointer = Some(pointer);
                kept.frontmost = frontmost;
            }
            Inbound::Memory(text) => kept.memory = Some(text),
            Inbound::WakeStart { words, sensitivity } => {
                kept.wake = Some(WakeStart {
                    words,
                    sensitivity: Some(sensitivity),
                })
            }
            Inbound::WakeStop => kept.wake = None,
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
            Inbound::Ask { .. }
            | Inbound::AudioEnd { .. }
            | Inbound::LiveStart { .. }
            | Inbound::InsertAnswer(_)
            | Inbound::Task { .. } => out.send(SessionEvent::Error {
                code: "offline".into(),
                message: "Not connected to the brain yet. Try again in a moment.".into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S11d: with no task, no Live and no command just run, the app in
    /// front is left alone: no focus read, no `client.state`.
    #[test]
    fn the_state_is_read_only_while_the_agent_works() {
        let now = Instant::now();
        assert!(!reports_state(false, false, None, now));
        assert!(reports_state(true, false, None, now));
        assert!(reports_state(false, true, None, now));
        assert!(reports_state(false, false, Some(now), now + ACT_STATE / 2), "the focus after an MCP act");
        assert!(!reports_state(false, false, Some(now), now + ACT_STATE * 2));
    }

    /// S8: two seconds of failed grabs tell the brain and the app, a frame
    /// clears it, and a hold that does not end stops the task by name.
    #[test]
    fn a_frame_hold_is_reported_cleared_and_ends_the_task() {
        let t0 = Instant::now();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let mut w = HoldWatch::default();
        let fail = || Err::<(), String>("focus on a password field without bounds".into());
        assert_eq!(w.grab(fail(), at(0.0), 50.0), HoldStep::Nothing);
        assert_eq!(w.grab(fail(), at(1.0), 51.0), HoldStep::Nothing);
        assert_eq!(
            w.grab(fail(), at(2.0), 52.0),
            HoldStep::Held("focus on a password field without bounds".into(), 50.0)
        );
        assert_eq!(w.grab(fail(), at(3.0), 53.0), HoldStep::Nothing, "said once");
        assert_eq!(w.grab(Ok(()), at(4.0), 54.0), HoldStep::Cleared);
        assert_eq!(w.grab(Ok(()), at(5.0), 55.0), HoldStep::Nothing);
        // A hold that lasts: stopped once, by name.
        for s in 0..22 {
            let step = w.grab(Err("x".repeat(500)), at(10.0 + s as f64), 60.0 + s as f64);
            if let HoldStep::Held(why, _) = &step {
                assert_eq!(why.chars().count(), MAX_HOLD_REASON, "fits the protocol");
            }
        }
        match w.grab(Err("still".into()), at(32.0), 82.0) {
            HoldStep::Stop(why) => assert_eq!(why, "still"),
            other => panic!("{other:?}"),
        }
        assert_eq!(w.grab(Err("still".into()), at(40.0), 90.0), HoldStep::Nothing, "stopped once");
        assert_eq!(w.reset(), HoldStep::Cleared);
        assert_eq!(w.reset(), HoldStep::Nothing);
        assert!(HOLD_AFTER <= Duration::from_secs(2) && HOLD_STOP_AFTER <= Duration::from_secs(30));
    }
}
