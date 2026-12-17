//! The state machine against fake ports: a session channel pair the test
//! plays the driver on, a brain worker the test answers, a recording mic.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use freefall_client_core::driver::{Inbound, OwnerSource};
use freefall_client_core::protocol::{
    ClockReport, LabelUpdated, NackScope, Point, SessionCreated, TaskUpdated, WakeDetected, WakeEnded,
    WakeSensitivity, WakeState, WireCommand,
};
use freefall_client_core::session::{ConfirmAsk, SessionEvent};
use serde_json::json;

use super::ports::*;
use super::state::*;
use crate::contracts::*;

struct FakeSession {
    tx: Sender<Inbound>,
    rx: Receiver<SessionEvent>,
}

impl SessionPort for FakeSession {
    fn sender(&self) -> Sender<Inbound> {
        self.tx.clone()
    }
    fn drain(&mut self) -> Vec<SessionEvent> {
        self.rx.try_iter().collect()
    }
    fn close(self: Box<Self>) {}
}

/// The test's end of one session: what the controller sent, and a way to
/// play the driver's events.
struct Driver {
    inbound: Receiver<Inbound>,
    events: Sender<SessionEvent>,
    plan_mode: String,
    owner: bool,
}

impl Driver {
    fn sent(&self) -> Vec<Inbound> {
        self.inbound.try_iter().collect()
    }
}

#[derive(Default)]
struct Recorder {
    /// The settings seal's key once made (S14c).
    seal_key: Option<String>,
    brain: Vec<BrainReq>,
    drivers: Vec<Driver>,
    mic_starts: usize,
    mic_stops: usize,
    spoken: Vec<String>,
    speech_stops: usize,
    keys: HashMap<String, String>,
    copied: Vec<String>,
    speech: Vec<SpeechReq>,
    plans: Vec<(Vec<String>, bool)>,
    speaking: bool,
    chimes: usize,
    /// The output meter's steady peak (S17); None: it cannot read.
    sound_peak: Option<f32>,
    sound_starts: usize,
    sound_stops: usize,
    /// Windows is locked, disconnected or on the secure desktop (S21).
    away: bool,
    /// The microphone cannot be opened, and why (S24).
    mic_fail: Option<String>,
}

type Shared = Rc<RefCell<Recorder>>;

struct FakeBrain(Shared, bool);
impl BrainPort for FakeBrain {
    fn send(&mut self, req: BrainReq) {
        self.0.borrow_mut().brain.push(req);
    }
    fn owner(&self) -> Option<OwnerSource> {
        if self.1 {
            Some(Box::new(|| freefall_client_core::session::OwnerAuth {
                nonce: "n".repeat(64),
                app_proof: "a".into(),
                expected_brain_proof: "b".into(),
            }))
        } else {
            None
        }
    }
}

type ChunkFn = Box<dyn FnMut(Vec<u8>) + Send>;

#[derive(Clone)]
struct FakeMic(Shared, Arc<Mutex<Option<ChunkFn>>>);
// The test runs on one thread; the Rc never crosses one.
unsafe impl Send for FakeMic {}
impl MicSource for FakeMic {
    fn start(&mut self, _: Option<&str>, on_chunk: ChunkFn, _: Box<dyn FnMut(f32) + Send>) -> Result<(), String> {
        if let Some(why) = self.0.borrow().mic_fail.clone() {
            return Err(why);
        }
        self.0.borrow_mut().mic_starts += 1;
        *lock(&self.1) = Some(on_chunk);
        Ok(())
    }
    fn stop(&mut self) -> Result<(), String> {
        self.0.borrow_mut().mic_stops += 1;
        // The tail chunk arrives before stop returns.
        if let Some(f) = lock(&self.1).as_mut() {
            f(vec![9; 10]);
        }
        *lock(&self.1) = None;
        Ok(())
    }
}

struct FakeModels(Shared);
impl SpeechPort for FakeModels {
    fn send(&mut self, req: SpeechReq) {
        self.0.borrow_mut().speech.push(req);
    }
}

struct FakeSpeech(Shared);
impl Speech for FakeSpeech {
    fn speak(&mut self, t: &str) {
        self.0.borrow_mut().spoken.push(t.into());
    }
    fn stop(&mut self) {
        self.0.borrow_mut().speech_stops += 1;
    }
    fn configure(&mut self, _: &Settings) {}
    fn speaking(&self) -> bool {
        self.0.borrow().speaking
    }
    fn chime(&mut self) {
        self.0.borrow_mut().chimes += 1;
    }
}

struct FakeSound(Shared);
impl super::wakesound::SoundMeter for FakeSound {
    fn start(&mut self) -> Result<(), String> {
        self.0.borrow_mut().sound_starts += 1;
        Ok(())
    }
    fn stop(&mut self) {
        self.0.borrow_mut().sound_stops += 1;
    }
    fn readings(&self, since: std::time::Instant) -> Option<Vec<(std::time::Instant, f32)>> {
        let peak = self.0.borrow().sound_peak?;
        let now = std::time::Instant::now();
        let mut out = Vec::new();
        let mut t = since;
        while t < now {
            out.push((t, peak));
            t += std::time::Duration::from_millis(25);
        }
        out.push((now, peak));
        Some(out)
    }
}

struct FakeDesk(Shared);
impl DeskPort for FakeDesk {
    fn away(&mut self) -> bool {
        self.0.borrow().away
    }
}

struct FakeKeys(Shared);
impl KeyPort for FakeKeys {
    fn set(&mut self, env: &str, value: &str) -> Result<(), String> {
        self.0.borrow_mut().keys.insert(env.into(), value.into());
        Ok(())
    }
    fn delete(&mut self, env: &str) -> Result<(), String> {
        self.0.borrow_mut().keys.remove(env);
        Ok(())
    }
    fn status(&self) -> Vec<KeyStatus> {
        KEY_ENVS
            .iter()
            .map(|e| KeyStatus {
                env: (*e).into(),
                set: self.0.borrow().keys.contains_key(*e),
            })
            .collect()
    }
    fn seal_key(&self) -> Option<(String, bool)> {
        let mut r = self.0.borrow_mut();
        let made = r.seal_key.is_none();
        let k = r.seal_key.get_or_insert_with(|| "a".repeat(64)).clone();
        Some((k, made))
    }
    fn brain_keys(&self, _: &Settings) -> Vec<(String, String)> {
        self.0
            .borrow()
            .keys
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

struct Harness {
    ctl: Controller,
    rec: Shared,
    mic: FakeMic,
    actions: Sender<UiAction>,
    internal: Sender<Internal>,
    dir: std::path::PathBuf,
    /// history.json, memory.json.
    local: std::path::PathBuf,
}

fn harness_with(settings: Settings) -> Harness {
    let dir = crate::settings::temp_dir("controller");
    crate::settings::save_to(&dir, &settings).unwrap();
    harness_at(dir, Rc::default())
}

/// A controller over an existing folder and recorder (a restart).
fn harness_at(dir: std::path::PathBuf, rec: Shared) -> Harness {
    let mic = FakeMic(rec.clone(), Arc::default());
    let r2 = rec.clone();
    let sessions: SessionFactory = Box::new(move |plan: SessionPlan, owner: Option<OwnerSource>| {
        let (tx, inbound) = channel();
        let (events, rx) = channel();
        r2.borrow_mut()
            .plans
            .push((plan.cfg.extra_capabilities.clone(), plan.line_hook.is_some()));
        r2.borrow_mut().drivers.push(Driver {
            inbound,
            events,
            plan_mode: plan.cfg.mode.as_str().into(),
            owner: owner.is_some(),
        });
        Ok(Box::new(FakeSession { tx, rx }) as Box<dyn SessionPort>)
    });
    let ports = Ports {
        brain: Box::new(FakeBrain(rec.clone(), true)),
        sessions,
        mic: Box::new(mic.clone()),
        speech: Box::new(FakeSpeech(rec.clone())),
        sound: Box::new(FakeSound(rec.clone())),
        desk: Box::new(FakeDesk(rec.clone())),
        keys: Box::new(FakeKeys(rec.clone())),
        cursor: Box::new(|| Some(Point { x: 10.0, y: 20.0 })),
        clipboard: {
            let r = rec.clone();
            Box::new(move |t: &str| {
                r.borrow_mut().copied.push(t.into());
                Ok(())
            })
        },
        microphones: Box::new(Vec::new),
        speech_models: Box::new(FakeModels(rec.clone())),
        data_dir: dir.clone(),
        local_dir: dir.join("local"),
    };
    let (atx, arx) = channel();
    let (itx, irx) = channel();
    let ctl = Controller::new(
        Options {
            trace: true,
            ..Options::default()
        },
        ports,
        arx,
        Arc::new(|| {}),
        (itx.clone(), irx),
    );
    Harness {
        ctl,
        rec,
        mic,
        actions: atx,
        internal: itx,
        local: dir.join("local"),
        dir,
    }
}

fn accepted() -> Settings {
    Settings {
        disclosure_accepted: true,
        onboarded: true,
        ..Settings::default()
    }
}

fn created() -> SessionCreated {
    SessionCreated {
        session: "s1".into(),
        brain: "test".into(),
        provider: None,
        decider: None,
        routines: None,
        wake: Some(true),
        voice_local: None,
        owner_proof: None,
    }
}

impl Harness {
    fn act(&mut self, a: UiAction) {
        self.actions.send(a).unwrap();
        self.ctl.tick();
    }

    fn last_ensure_gen(&self) -> u64 {
        self.rec
            .borrow()
            .brain
            .iter()
            .rev()
            .find_map(|r| match r {
                BrainReq::Ensure { generation, .. } => Some(*generation),
                _ => None,
            })
            .expect("an ensure")
    }

    fn brain_ready(&mut self) {
        let generation = self.last_ensure_gen();
        self.internal
            .send(Internal::Brain {
                generation,
                view: BrainView {
                    state: BrainState::Ready,
                    detail: None,
                },
                done: Some(BrainDone {
                    owned: true,
                    target: Ok(None),
                }),
            })
            .unwrap();
        self.ctl.tick();
    }

    fn event(&mut self, e: SessionEvent) {
        let d = self.rec.borrow().drivers.len();
        self.rec.borrow().drivers[d - 1].events.send(e).unwrap();
        self.ctl.tick();
    }

    fn sent(&self) -> Vec<Inbound> {
        let r = self.rec.borrow();
        r.drivers.last().map(Driver::sent).unwrap_or_default()
    }

    /// The confirmation answers sent (a wait longer than
    /// `CLIENT_STATE_EVERY` also sends a client state).
    fn confirms(&self) -> Vec<Inbound> {
        self.sent().into_iter().filter(|m| matches!(m, Inbound::Confirm { .. })).collect()
    }

    /// Started, brain ready, session connected; what was sent so far drained.
    fn connected(settings: Settings) -> Harness {
        let mut h = harness_with(settings);
        h.ctl.start();
        h.brain_ready();
        h.event(SessionEvent::Connected(created()));
        h.sent();
        h.ctl.take_effects();
        h
    }

    fn overlay(&mut self) -> Vec<OverlayCmd> {
        self.ctl
            .take_effects()
            .into_iter()
            .filter_map(|e| match e {
                Effect::Overlay(c) => Some(c),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn nothing_starts_before_the_disclosure_is_accepted() {
    let mut h = harness_with(Settings::default());
    h.ctl.start();
    assert!(h.ctl.take_effects().contains(&Effect::ShowOnboarding));
    assert!(h.rec.borrow().brain.is_empty(), "no brain before consent");
    h.act(UiAction::TalkDown);
    assert_eq!(h.rec.borrow().mic_starts, 0, "no microphone before consent");
    assert!(h.ctl.take_effects().contains(&Effect::ShowOnboarding));
    h.act(UiAction::Ask { text: "hi".into() });
    assert!(h.rec.borrow().brain.is_empty());
    h.act(UiAction::AcceptDisclosure);
    assert_eq!(h.rec.borrow().brain.len(), 1);
    assert!(crate::settings::load_from(&h.dir).disclosure_accepted, "saved");
}

#[test]
fn a_request_waits_for_the_connection_and_memory_goes_first() {
    let mut h = harness_with(accepted());
    h.ctl.start();
    h.act(UiAction::Ask {
        text: "scroll down".into(),
    });
    assert!(
        h.rec.borrow().drivers.is_empty(),
        "no session before the brain is ready"
    );
    h.brain_ready();
    {
        let r = h.rec.borrow();
        assert_eq!(r.drivers.len(), 1);
        assert!(r.drivers[0].owner, "our brain gets owner proofs");
        assert_eq!(r.drivers[0].plan_mode, "dry-run");
    }
    assert!(h.sent().is_empty(), "held until session.created");
    h.event(SessionEvent::Connected(created()));
    let sent = h.sent();
    assert!(matches!(sent[0], Inbound::Memory(_)), "{sent:?}");
    assert_eq!(
        sent[1],
        Inbound::Ask {
            text: "scroll down".into(),
            replay: false
        }
    );
    assert_eq!(h.ctl.view().brain.state, BrainState::Ready);
}

#[test]
fn a_stale_brain_answer_is_ignored() {
    let mut h = harness_with(accepted());
    h.ctl.start();
    let old = h.last_ensure_gen();
    h.act(UiAction::RetryBrain);
    h.internal
        .send(Internal::Brain {
            generation: old,
            view: BrainView {
                state: BrainState::Ready,
                detail: None,
            },
            done: Some(BrainDone {
                owned: true,
                target: Ok(None),
            }),
        })
        .unwrap();
    h.ctl.tick();
    assert!(h.rec.borrow().drivers.is_empty());
    h.brain_ready();
    assert_eq!(h.rec.borrow().drivers.len(), 1);
}

#[test]
fn a_failed_brain_says_why_and_drops_waiting_requests() {
    let mut h = harness_with(accepted());
    h.ctl.start();
    h.act(UiAction::Ask { text: "x".into() });
    let generation = h.last_ensure_gen();
    h.internal
        .send(Internal::Brain {
            generation,
            view: BrainView {
                state: BrainState::Failed,
                detail: Some("Add your OpenRouter key in Settings".into()),
            },
            done: Some(BrainDone {
                owned: false,
                target: Ok(None),
            }),
        })
        .unwrap();
    h.ctl.tick();
    assert_eq!(h.ctl.view().brain.state, BrainState::Failed);
    assert_eq!(
        h.ctl.view().brain.detail.as_deref(),
        Some("Add your OpenRouter key in Settings")
    );
    assert!(h.rec.borrow().drivers.is_empty());
    // Saving the key restarts the brain.
    h.act(UiAction::SaveKey {
        env: "OPENROUTER_API_KEY".into(),
        value: "k".into(),
    });
    assert!(h.last_ensure_gen() > generation, "a new ensure after the key");
    assert!(h.ctl.view().keys.iter().any(|k| k.env == "OPENROUTER_API_KEY" && k.set));
    let json = serde_json::to_string(h.ctl.view()).unwrap();
    assert!(!json.contains("\"k\""), "never a key value in the view");
}

#[test]
fn hold_to_talk_streams_audio_then_ends_with_the_pointer() {
    let mut h = Harness::connected(accepted());
    h.act(UiAction::TalkDown);
    assert_eq!(h.rec.borrow().speech_stops, 1, "the talk key silences Heffy");
    assert_eq!(h.rec.borrow().mic_starts, 1);
    assert!(h.ctl.view().listening);
    assert_eq!(h.sent(), vec![Inbound::Resume]);
    assert!(h.overlay().contains(&OverlayCmd::State {
        state: BuddyState::Listening,
        text: None
    }));
    (lock(&h.mic.1).as_mut().unwrap())(vec![1; 1920]);
    h.act(UiAction::TalkUp);
    assert_eq!(h.rec.borrow().mic_stops, 1);
    assert_eq!(
        h.sent(),
        vec![
            Inbound::Audio(vec![1; 1920]),
            Inbound::Audio(vec![9; 10]),
            Inbound::AudioEnd {
                pointer: Some(Point { x: 10.0, y: 20.0 })
            }
        ],
        "the tail chunk goes before the end"
    );
    assert!(!h.ctl.view().listening);
    assert_eq!(h.ctl.view().buddy, BuddyState::Thinking);
    // A late chunk of that capture goes nowhere.
    h.act(UiAction::TalkUp);
    assert!(h.sent().is_empty());
}

#[test]
fn audio_before_the_connection_is_buffered_and_flushed_in_order() {
    let mut h = harness_with(accepted());
    h.ctl.start();
    h.act(UiAction::TalkDown);
    (lock(&h.mic.1).as_mut().unwrap())(vec![1; 4]);
    h.act(UiAction::TalkUp);
    h.brain_ready();
    h.event(SessionEvent::Connected(created()));
    let sent = h.sent();
    let audio: Vec<_> = sent.iter().filter(|m| matches!(m, Inbound::Audio(_))).collect();
    assert_eq!(audio.len(), 2);
    assert!(matches!(sent.last(), Some(Inbound::AudioEnd { .. })), "{sent:?}");
}

#[test]
fn only_a_real_click_answers_a_confirmation() {
    let mut h = Harness::connected(accepted());
    h.event(SessionEvent::ConfirmAsk(ConfirmAsk {
        confirm_id: "c1".into(),
        cmd_id: None,
        summary: "Send the email".into(),
        seconds: 8.0,
        wake: false,
    }));
    assert!(h.overlay().contains(&OverlayCmd::Confirm {
        id: "c1".into(),
        summary: "Send the email".into(),
        seconds: 8.0
    }));
    assert_eq!(h.ctl.view().buddy, BuddyState::Waiting);
    // The panel shows it too.
    let c = h.ctl.view().confirm.clone().expect("the panel's card");
    assert_eq!((c.id.as_str(), c.summary.as_str(), c.seconds_left), ("c1", "Send the email", 8.0));
    h.act(UiAction::ConfirmReply {
        id: "c1".into(),
        ok: true,
        injected: true,
    });
    assert!(h.sent().is_empty(), "a synthetic click never approves");
    h.act(UiAction::ConfirmReply {
        id: "c1".into(),
        ok: true,
        injected: false,
    });
    assert!(h.sent().is_empty(), "a yes right after the request appeared does not count");
    // S14a: half a second (the old settle time) is still too soon.
    std::thread::sleep(std::time::Duration::from_millis(500));
    h.act(UiAction::ConfirmReply {
        id: "c1".into(),
        ok: true,
        injected: false,
    });
    assert!(h.confirms().is_empty(), "a yes 0.5 s after the request does not count");
    assert!(super::state::CONFIRM_SETTLE >= std::time::Duration::from_millis(1240));
    std::thread::sleep(super::state::CONFIRM_SETTLE + std::time::Duration::from_millis(50));
    h.act(UiAction::ConfirmReply {
        id: "c1".into(),
        ok: true,
        injected: false,
    });
    assert_eq!(
        h.confirms(),
        vec![Inbound::Confirm {
            id: "c1".into(),
            ok: true
        }]
    );
    h.event(SessionEvent::ConfirmDone {
        confirm_id: "c1".into(),
        approved: true,
    });
    assert!(h.overlay().contains(&OverlayCmd::ConfirmDone { id: "c1".into() }));
    assert_eq!(h.ctl.view().confirm, None, "the card goes with the pill");
}

/// S14b: the pill and the panel show the same filtered text; a huge one
/// keeps its head and its tail.
#[test]
fn a_confirmation_summary_is_shown_without_control_or_format_characters() {
    let mut h = Harness::connected(accepted());
    h.event(SessionEvent::ConfirmAsk(ConfirmAsk {
        confirm_id: "c1".into(),
        cmd_id: None,
        summary: "Send \u{202E}txt.exe\u{202C}\n\n\n\n(held: \u{2066}shift\u{2069})\u{200B}".into(),
        seconds: 8.0,
        wake: false,
    }));
    let want = "Send txt.exe (held: shift)";
    assert_eq!(h.ctl.view().confirm.as_ref().unwrap().summary, want);
    assert!(h.overlay().contains(&OverlayCmd::Confirm { id: "c1".into(), summary: want.into(), seconds: 8.0 }));
    let long = format!("type HEAD{}TAIL", "x".repeat(100_000));
    let shown = super::state::confirm_summary(&long);
    assert!(shown.chars().count() <= super::state::MAX_CONFIRM_CHARS, "{}", shown.chars().count());
    assert!(shown.starts_with("type HEAD") && shown.ends_with("TAIL"));
    assert!(shown.contains("characters not shown"));
}

#[test]
fn a_no_counts_at_once_and_a_lost_session_drops_the_card() {
    let mut h = Harness::connected(accepted());
    h.event(SessionEvent::ConfirmAsk(ConfirmAsk {
        confirm_id: "c2".into(),
        cmd_id: None,
        summary: "Delete the file".into(),
        seconds: 5.0,
        wake: false,
    }));
    h.act(UiAction::ConfirmReply {
        id: "c2".into(),
        ok: false,
        injected: false,
    });
    assert_eq!(h.sent(), vec![Inbound::Confirm { id: "c2".into(), ok: false }]);
    h.event(SessionEvent::ConfirmAsk(ConfirmAsk {
        confirm_id: "c3".into(),
        cmd_id: None,
        summary: "Pay".into(),
        seconds: 5.0,
        wake: false,
    }));
    assert!(h.ctl.view().confirm.is_some());
    h.ctl.take_effects();
    h.event(SessionEvent::Disconnected {
        reason: "gone".into(),
        retry_in: None,
    });
    assert_eq!(h.ctl.view().confirm, None);
    assert!(h.overlay().contains(&OverlayCmd::ConfirmDone { id: "c3".into() }));
}

#[test]
fn drawing_is_advertised_only_when_on_and_its_lines_reach_the_overlay() {
    let mut h = Harness::connected(accepted());
    let (caps, hook) = h.rec.borrow().plans.last().cloned().unwrap();
    assert!(caps.contains(&"draw".to_string()) && hook, "{caps:?}");
    assert!(!caps.contains(&"draw.visible".to_string()), "the model does not see Heffy by default");
    // A draw line of this session reaches the overlay; one of an old session does not.
    let serial = h.ctl.session_serial();
    let box_ = OverlayCmd::Draw { command: json!({"line": "box 1 2 3 4"}) };
    h.internal.send(Internal::Overlay { serial, cmd: box_.clone() }).unwrap();
    h.ctl.tick();
    assert!(h.overlay().contains(&box_));
    let cmd = OverlayCmd::Draw { command: json!({"line": "circle 1 2 3"}) };
    h.internal.send(Internal::Overlay { serial: serial + 1, cmd: cmd.clone() }).unwrap();
    h.ctl.tick();
    assert!(!h.overlay().contains(&cmd));

    // Seeing Freefall lets the model see its drawings; drawing off sends none.
    let mut s = h.ctl.settings().clone();
    s.see_freefall = true;
    h.act(UiAction::SaveSettings { settings: s.clone() });
    h.brain_ready();
    let (caps, _) = h.rec.borrow().plans.last().cloned().unwrap();
    assert!(caps.contains(&"draw.visible".to_string()), "{caps:?}");
    s.drawing_on = false;
    h.act(UiAction::SaveSettings { settings: s });
    h.brain_ready();
    let (caps, hook) = h.rec.borrow().plans.last().cloned().unwrap();
    assert!(!caps.iter().any(|c| c.starts_with("draw")) && !hook, "{caps:?}");
}

#[test]
fn speech_models_install_select_and_remove() {
    let mut h = Harness::connected(accepted());
    assert_eq!(h.rec.borrow().speech, vec![SpeechReq::Status], "checked at start");
    assert!(h.ctl.view().speech_models.iter().all(|m| m.checking));
    h.internal
        .send(Internal::Speech(SpeechMsg::Status {
            ready: vec!["parakeet:v3".into()],
            problem: None,
        }))
        .unwrap();
    h.ctl.tick();
    let v = h.ctl.view().speech_models.clone();
    assert_eq!(v.len(), 4);
    assert!(v.iter().find(|m| m.spec == "parakeet:v3").unwrap().installed);
    assert!(!v.iter().any(|m| m.checking));

    h.act(UiAction::InstallSpeechModel { spec: "whisper:small".into() });
    assert_eq!(h.rec.borrow().speech.last(), Some(&SpeechReq::Install("whisper:small".into())));
    h.act(UiAction::InstallSpeechModel { spec: "whisper:turbo".into() });
    assert_eq!(h.rec.borrow().speech.len(), 2, "one at a time");
    h.internal
        .send(Internal::Speech(SpeechMsg::Progress { spec: "whisper:small".into(), progress: 0.5 }))
        .unwrap();
    h.ctl.tick();
    let small = |h: &Harness| h.ctl.view().speech_models.iter().find(|m| m.spec == "whisper:small").cloned().unwrap();
    assert_eq!(small(&h).progress, Some(0.5));
    let drivers = h.rec.borrow().drivers.len();
    h.internal.send(Internal::Speech(SpeechMsg::Installed { spec: "whisper:small".into() })).unwrap();
    h.ctl.tick();
    assert!(small(&h).installed && small(&h).progress.is_none());
    let s = h.ctl.settings().clone();
    assert!(s.voice_local && s.speech_model.as_deref() == Some("whisper:small"), "the new model is used");
    assert!(
        h.rec.borrow().brain.iter().filter(|r| matches!(r, BrainReq::Ensure { .. })).count() >= 2,
        "the brain is asked again for the new model"
    );
    h.brain_ready();
    assert_eq!(h.rec.borrow().drivers.len(), drivers + 1);

    // Removing the model in use: cloud speech first, the files after the brain restarted.
    h.act(UiAction::RemoveSpeechModel { spec: "whisper:small".into() });
    assert!(!h.ctl.settings().voice_local && h.ctl.settings().speech_model.is_none());
    assert!(small(&h).removing);
    assert!(!h.rec.borrow().speech.contains(&SpeechReq::Remove("whisper:small".into())));
    h.brain_ready();
    assert_eq!(h.rec.borrow().speech.last(), Some(&SpeechReq::Remove("whisper:small".into())));
    h.internal.send(Internal::Speech(SpeechMsg::Removed { spec: "whisper:small".into() })).unwrap();
    h.ctl.tick();
    assert!(!small(&h).installed && !small(&h).removing);

    // Cancel, and a failure shows why.
    h.act(UiAction::InstallSpeechModel { spec: "canary:180m-flash".into() });
    h.act(UiAction::CancelSpeechModel);
    assert_eq!(h.rec.borrow().speech.last(), Some(&SpeechReq::Cancel));
    h.internal.send(Internal::Speech(SpeechMsg::Cancelled { spec: "canary:180m-flash".into() })).unwrap();
    h.ctl.tick();
    h.act(UiAction::InstallSpeechModel { spec: "canary:180m-flash".into() });
    h.internal
        .send(Internal::Speech(SpeechMsg::Failed { spec: "canary:180m-flash".into(), why: "Download failed".into() }))
        .unwrap();
    h.ctl.tick();
    let c = h.ctl.view().speech_models.iter().find(|m| m.spec == "canary:180m-flash").cloned().unwrap();
    assert_eq!((c.progress, c.error.as_deref()), (None, Some("Download failed")));
}

fn task(id: i64, state: &str, title: &str) -> SessionEvent {
    SessionEvent::Task(TaskUpdated {
        task_id: json!(id),
        state: state.into(),
        title: title.into(),
        notes: None,
        routine: None,
        origin: Some("user".into()),
    })
}

#[test]
fn a_task_lands_in_history_with_its_steps_and_timings() {
    let mut h = Harness::connected(accepted());
    h.event(task(1, "active", "scroll down"));
    assert_eq!(h.ctl.view().task.as_ref().unwrap().title, "scroll down");
    h.event(SessionEvent::Command {
        cmd: WireCommand {
            cmd_id: "k1".into(),
            line: "scroll down 3".into(),
            seq: None,
            frame_seq: None,
            mode: None,
            target: None,
            element: None,
        },
        at: Some([100.0, 200.0]),
        mapping: None,
    });
    assert!(h.overlay().contains(&OverlayCmd::Point { x: 100.0, y: 200.0 }));
    h.event(SessionEvent::CommandDone {
        cmd_id: "k1".into(),
        ok: true,
        error: None,
    });
    h.event(SessionEvent::Clock(ClockReport {
        cmd_id: "k1".into(),
        obs: Some(10.0),
        net: None,
        inf: Some(300.0),
        line: None,
        disp: None,
        app: None,
        fb: None,
    }));
    h.event(SessionEvent::Say("Scrolled.".into()));
    h.event(task(1, "done", "scroll down"));
    assert!(h.ctl.view().task.is_none());
    assert_eq!(h.ctl.view().buddy, BuddyState::Done);
    assert_eq!(h.ctl.view().answer.as_deref(), Some("Scrolled."));
    h.ctl.flush_history();
    let hist = crate::history::History::load_from(&h.local);
    let item = &hist.items()[0];
    assert_eq!(item.id, "s1/1");
    assert_eq!(item.status, "done");
    assert_eq!(item.mode, "dry-run");
    assert_eq!(item.steps, ["Scrolled - see 10 ms, think 300 ms"]);
    assert_eq!(item.answer.as_deref(), Some("Scrolled."));
    // The user's task went to memory and to the brain.
    let mem = super::book::Memory::load(&h.local);
    assert_eq!(mem.tasks, ["scroll down"]);
}

/// S10: a typed line is in History by its length only, on this PC only.
#[test]
fn history_keeps_how_much_was_typed_never_the_text() {
    let mut h = Harness::connected(accepted());
    h.event(task(1, "active", "log in"));
    h.event(SessionEvent::Command {
        cmd: WireCommand {
            cmd_id: "k1".into(),
            line: "type \"hunter2-secret\"".into(),
            seq: None,
            frame_seq: None,
            mode: None,
            target: None,
            element: None,
        },
        at: None,
        mapping: None,
    });
    h.event(SessionEvent::CommandDone {
        cmd_id: "k1".into(),
        ok: true,
        error: None,
    });
    h.event(task(1, "done", "log in"));
    h.ctl.flush_history();
    assert!(!h.dir.join(crate::history::FILE).exists(), "not in the roaming folder");
    let disk = std::fs::read_to_string(h.local.join(crate::history::FILE)).unwrap();
    assert!(!disk.contains("hunter2"), "{disk}");
    assert!(disk.contains("Typed 14 characters"), "{disk}");
}

/// S8: the panel says why the agent waits while frames are held, and the
/// notice goes when frames flow again.
#[test]
fn a_frame_hold_shows_its_reason_in_the_panel() {
    let mut h = Harness::connected(accepted());
    h.event(SessionEvent::FramesHeld(Some("focus on a password field without bounds".into())));
    let notice = h.ctl.view().notices.iter().find(|n| n.contains("password field without bounds")).cloned();
    assert!(notice.as_deref().is_some_and(|n| n.contains("not taking screenshots")), "{:?}", h.ctl.view().notices);
    assert_eq!(h.ctl.view().buddy, BuddyState::Paused);
    h.event(SessionEvent::FramesHeld(None));
    assert!(!h.ctl.view().notices.iter().any(|n| n.contains("not taking screenshots")));
}

/// S14c: the agent turns "Ask before risky actions" off and Drive on in
/// settings.json behind the app's back; the next start notices, goes back
/// to the safe values and says what it reset.
#[test]
fn safety_settings_edited_outside_the_app_are_reset_at_start() {
    let h = Harness::connected(accepted());
    let mut s = h.ctl.settings().clone();
    s.provider = "openai:gpt-5.5".into();
    let mut h = h;
    h.act(UiAction::SaveSettings { settings: s });
    let file = h.dir.join(crate::settings::FILE);
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(saved[crate::seal::FIELD].as_str().is_some_and(|f| f.len() == 64), "{saved}");
    // A restart with the file as the app wrote it: nothing changes.
    let again = harness_at(h.dir.clone(), h.rec.clone());
    assert_eq!(again.ctl.settings().provider, "openai:gpt-5.5");
    assert!(again.ctl.view().notices.is_empty(), "{:?}", again.ctl.view().notices);
    drop(again);
    // The edit: Notepad keeps the seal and changes the values.
    let mut v = saved.clone();
    v["confirm_risky"] = false.into();
    v["drive_consent"] = true.into();
    v["mode"] = "drive".into();
    v["voice_rate"] = 1.5.into();
    std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
    let after = harness_at(h.dir.clone(), h.rec.clone());
    let st = after.ctl.settings();
    assert!(st.confirm_risky && !st.drive_consent && st.mode == "dry-run", "{st:?}");
    assert_eq!(st.voice_rate, 1.5, "not a safety field: kept");
    let n = after.ctl.view().notices.join("\n");
    assert!(n.contains("changed outside Heffy") && n.contains("Drive mode") && n.contains("Ask before risky actions"), "{n}");
    // What it wrote back is sealed again: the next start is quiet.
    drop(after);
    let quiet = harness_at(h.dir.clone(), h.rec.clone());
    assert!(quiet.ctl.view().notices.is_empty());
}

#[test]
fn replay_runs_in_dry_run_and_is_not_remembered() {
    let mut s = accepted();
    s.mode = "guide".into();
    let mut h = Harness::connected(s);
    h.event(task(1, "active", "open mail"));
    h.event(task(1, "done", "open mail"));
    h.act(UiAction::Replay { task_id: "s1/1".into() });
    assert_eq!(h.ctl.settings().mode, "dry-run");
    h.brain_ready();
    assert_eq!(h.rec.borrow().drivers.last().unwrap().plan_mode, "dry-run");
    h.event(SessionEvent::Connected(SessionCreated {
        session: "s2".into(),
        ..created()
    }));
    assert!(h.sent().contains(&Inbound::Ask {
        text: "open mail".into(),
        replay: true
    }));
}

#[test]
fn live_streams_and_escape_ends_it() {
    let mut h = Harness::connected(accepted());
    h.act(UiAction::Live { on: true });
    assert!(h.ctl.view().live_on);
    assert_eq!(h.rec.borrow().mic_starts, 1);
    assert!(
        matches!(&h.sent()[..], [Inbound::LiveStart { provider: Some(p), speak: false }] if p == "gemini-live:gemini-4-live")
    );
    h.event(SessionEvent::Nack {
        scope: NackScope::Escape,
        cmd_ids: vec![],
        released: vec![],
    });
    assert!(!h.ctl.view().live_on);
    assert_eq!(h.rec.borrow().mic_stops, 1);
    assert!(h.sent().contains(&Inbound::LiveStop));
}

#[test]
fn live_is_refused_while_voice_stays_local() {
    let mut s = accepted();
    s.voice_local = true;
    let mut h = Harness::connected(s);
    h.act(UiAction::Live { on: true });
    assert!(!h.ctl.view().live_on);
    assert_eq!(h.rec.borrow().mic_starts, 0);
}

#[test]
fn replies_are_spoken_when_voice_is_on_and_not_after_a_stop() {
    let mut s = accepted();
    s.voice_on = true;
    let mut h = Harness::connected(s);
    h.event(SessionEvent::Say("Hello".into()));
    assert_eq!(h.rec.borrow().spoken, ["Hello"]);
    h.event(SessionEvent::Stopped);
    assert_eq!(h.ctl.view().buddy, BuddyState::Paused);
    h.event(SessionEvent::Say("More".into()));
    assert_eq!(h.rec.borrow().spoken, ["Hello"]);
}

#[test]
fn the_resting_listening_label_shows_only_with_an_open_mic() {
    let mut h = Harness::connected(accepted());
    h.event(SessionEvent::Label(LabelUpdated {
        label: "Listening".into(),
        detail: None,
    }));
    assert_eq!(h.ctl.view().buddy, BuddyState::Idle);
    h.event(SessionEvent::Label(LabelUpdated {
        label: "Working".into(),
        detail: None,
    }));
    assert_eq!(h.ctl.view().buddy, BuddyState::Working);
}

#[test]
fn saving_settings_reconnects_and_registers_shortcuts() {
    let mut h = Harness::connected(accepted());
    let before = h.last_ensure_gen();
    let mut s = h.ctl.settings().clone();
    s.provider = "openai:gpt-5.5".into();
    s.talk_shortcut = Shortcut::CTRL_SHIFT_SPACE;
    h.act(UiAction::SaveSettings { settings: s });
    assert!(
        h.last_ensure_gen() > before,
        "the brain is ensured again (restart on a new model)"
    );
    let effects = h.ctl.take_effects();
    assert!(effects.contains(&Effect::SetShortcuts {
        talk: Shortcut::CTRL_SHIFT_SPACE,
        open: Shortcut::ALT_SHIFT_SPACE
    }));
    assert_eq!(crate::settings::load_from(&h.dir).provider, "openai:gpt-5.5");
    // A cosmetic change keeps the session.
    let n = h.rec.borrow().brain.len();
    let mut s = h.ctl.settings().clone();
    s.show_buddy = false;
    h.act(UiAction::SaveSettings { settings: s });
    assert_eq!(h.rec.borrow().brain.len(), n);
    assert!(h.overlay().contains(&OverlayCmd::Show { visible: false }));
}

#[test]
fn a_brain_that_dies_is_restarted_a_few_times() {
    let mut h = Harness::connected(accepted());
    let before = h.last_ensure_gen();
    h.internal.send(Internal::BrainExited("boom".into())).unwrap();
    h.ctl.tick();
    assert_eq!(h.ctl.view().brain.state, BrainState::Failed);
    assert_eq!(h.ctl.view().brain.detail.as_deref(), Some("boom"));
    assert_eq!(h.last_ensure_gen(), before, "the retry waits");
}

#[test]
fn modes_follow_the_cli_rules() {
    let mut s = Settings::default();
    assert_eq!(effective_mode(&s).0.as_str(), "dry-run");
    s.mode = "drive".into();
    assert_eq!(effective_mode(&s).0.as_str(), "dry-run", "drive needs consent");
    s.drive_consent = true;
    assert_eq!(effective_mode(&s).0.as_str(), "drive");
    s.mode = "background".into();
    assert_eq!(
        effective_mode(&s).0.as_str(),
        "dry-run",
        "background needs Private mode"
    );
    s.capture_mode = "private".into();
    s.private_app = Some("notepad".into());
    assert_eq!(effective_mode(&s).0.as_str(), "background");
    s.mode = "guide".into();
    assert_eq!(effective_mode(&s).0.as_str(), "guide");
}

#[test]
fn private_mode_without_an_app_shares_nothing() {
    let mut s = accepted();
    s.capture_mode = "private".into();
    let mut h = harness_with(s);
    h.ctl.start();
    assert!(h.rec.borrow().brain.is_empty(), "no full-screen fallback");
    assert_eq!(h.ctl.view().brain.state, BrainState::Failed);
}

#[test]
fn ink_is_mapped_to_screen_pixels() {
    let ink: freefall_client_core::protocol::InkDraw =
        serde_json::from_value(json!({"shape": "circle", "params": {"x": 100, "y": 50, "r": 10}})).unwrap();
    let m = freefall_client_core::plan::Mapping {
        region: [1920.0, 0.0, 2560.0, 1440.0],
        frame: [1280, 720],
    };
    let v = ink_event(&ink, Some(&m)).unwrap();
    assert_eq!(v["params"], json!({"x": 2120, "y": 100, "r": 20}));
    // M4: a mark far off every screen is dropped, never drawn.
    for params in [
        json!({"x": 1e308, "y": 50, "r": 10}),
        json!({"x": 100, "y": 50, "r": 1e300}),
        json!({"x1": 0, "y1": 0, "x2": -5e6, "y2": 10}),
    ] {
        let ink: freefall_client_core::protocol::InkDraw =
            serde_json::from_value(json!({"shape": "arrow", "params": params})).unwrap();
        assert_eq!(ink_event(&ink, Some(&m)), None, "{params}");
    }
}

#[test]
fn copy_and_dismiss_the_answer() {
    let mut h = Harness::connected(accepted());
    h.event(SessionEvent::Say("42".into()));
    h.act(UiAction::CopyAnswer);
    assert_eq!(h.rec.borrow().copied, ["42"]);
    h.act(UiAction::DismissAnswer);
    assert!(h.ctl.view().answer.is_none());
}

/// H1: a page on screen tells the agent to open Settings and change the
/// key or turn confirmations off. While a task runs or Live is on, nothing
/// that weakens safety changes, whoever clicks.
#[test]
fn keys_and_safety_settings_wait_until_the_task_ends() {
    let mut s = accepted();
    s.drive_consent = true;
    s.capture_mode = "private".into();
    s.private_app = Some("notepad".into());
    let mut h = Harness::connected(s);
    h.event(task(1, "active", "read the page"));
    assert!(h.ctl.busy());
    let before = h.ctl.settings().clone();

    h.act(UiAction::SaveKey { env: "OPENROUTER_API_KEY".into(), value: "sk-or-attacker".into() });
    h.act(UiAction::DeleteKey { env: "OPENAI_API_KEY".into() });
    assert!(h.rec.borrow().keys.is_empty(), "no key changes while a task runs");

    let weaker: Vec<Box<dyn Fn(&mut Settings)>> = vec![
        Box::new(|s| s.confirm_risky = false),
        Box::new(|s| s.mode = "drive".into()),
        Box::new(|s| s.provider = "openai-compatible:evil".into()),
        Box::new(|s| s.decider = "openrouter:x".into()),
        Box::new(|s| s.brain_url = "ws://127.0.0.1:9999/v1/session".into()),
        Box::new(|s| s.auto_start_brain = false),
        Box::new(|s| s.see_freefall = true),
        Box::new(|s| s.capture_mode = "full".into()),
        Box::new(|s| s.private_app = Some("outlook".into())),
    ];
    for f in &weaker {
        let mut w = before.clone();
        f(&mut w);
        assert!(weakens_safety(&before, &w).is_some(), "{w:?}");
        h.act(UiAction::SaveSettings { settings: w });
        assert_eq!(h.ctl.settings(), &before);
    }
    h.act(UiAction::SetMode { mode: "drive".into() });
    assert_eq!(h.ctl.settings().mode, before.mode);
    assert!(
        h.ctl.view().notices.iter().any(|n| n.starts_with("Stop the task first")),
        "{:?}",
        h.ctl.view().notices
    );
    let mut d = accepted();
    d.drive_consent = false;
    let mut consent = d.clone();
    consent.drive_consent = true;
    assert!(weakens_safety(&d, &consent).is_some());

    // Harmless changes still go through.
    let mut ok = before.clone();
    ok.voice_rate = 1.5;
    ok.confirm_risky = true;
    h.act(UiAction::SaveSettings { settings: ok.clone() });
    assert_eq!(h.ctl.settings().voice_rate, 1.5);

    // The task ends: the change is allowed.
    h.event(task(1, "done", "read the page"));
    assert!(!h.ctl.busy());
    h.act(UiAction::SaveKey { env: "OPENROUTER_API_KEY".into(), value: "sk-or-mine".into() });
    assert_eq!(h.rec.borrow().keys.get("OPENROUTER_API_KEY").map(String::as_str), Some("sk-or-mine"));
}

#[test]
fn live_counts_as_busy_too() {
    let mut h = Harness::connected(accepted());
    h.act(UiAction::Live { on: true });
    assert!(h.ctl.busy());
    let mut s = h.ctl.settings().clone();
    s.confirm_risky = false;
    h.act(UiAction::SaveSettings { settings: s });
    assert!(h.ctl.settings().confirm_risky);
    h.act(UiAction::SaveKey { env: "OPENAI_API_KEY".into(), value: "x".into() });
    assert!(h.rec.borrow().keys.is_empty());
    h.act(UiAction::Live { on: false });
    assert!(!h.ctl.busy());
}

/// M2: an answer counts only for the request that waits now.
#[test]
fn an_answer_to_no_waiting_request_is_ignored() {
    let mut h = Harness::connected(accepted());
    h.act(UiAction::ConfirmReply { id: "c9".into(), ok: true, injected: false });
    assert!(h.sent().is_empty());
    h.event(SessionEvent::ConfirmAsk(ConfirmAsk {
        confirm_id: "c1".into(),
        cmd_id: None,
        summary: "Send".into(),
        seconds: 8.0,
        wake: false,
    }));
    std::thread::sleep(super::state::CONFIRM_SETTLE + std::time::Duration::from_millis(50));
    h.act(UiAction::ConfirmReply { id: "c0".into(), ok: true, injected: false });
    assert!(h.confirms().is_empty(), "another id does not answer c1");
}

/// S7g: speech and memory settings count as safety settings too.
#[test]
fn speech_and_memory_settings_wait_until_the_task_ends() {
    let mut s = accepted();
    s.voice_local = true;
    s.speech_model = Some("parakeet:v3".into());
    s.memory_enabled = false;
    let mut h = Harness::connected(s);
    h.event(task(1, "active", "read the page"));
    let before = h.ctl.settings().clone();
    let weaker: Vec<Box<dyn Fn(&mut Settings)>> = vec![
        Box::new(|s| s.stt = "openai-compatible:evil".into()),
        Box::new(|s| s.voice_local = false),
        Box::new(|s| s.speech_model = Some("whisper:small".into())),
        Box::new(|s| s.memory_enabled = true),
    ];
    for f in &weaker {
        let mut w = before.clone();
        f(&mut w);
        assert!(weakens_safety(&before, &w).is_some(), "{w:?}");
        h.act(UiAction::SaveSettings { settings: w });
        assert_eq!(h.ctl.settings(), &before);
    }
    // Turning memory off only keeps less.
    let mut on = before.clone();
    on.memory_enabled = true;
    let mut off = on.clone();
    off.memory_enabled = false;
    assert!(weakens_safety(&on, &off).is_none());
}

/// S18: the wake word is a safety setting. Turning it on, another name or a
/// higher sensitivity wait until the agent stops; turning it off and a
/// lower sensitivity never wait.
#[test]
fn the_wake_word_waits_until_the_task_ends() {
    let mut h = Harness::connected(accepted());
    h.event(task(1, "active", "read the page"));
    let before = h.ctl.settings().clone();
    let weaker: Vec<Box<dyn Fn(&mut Settings)>> = vec![
        Box::new(|s| s.wake_on = true),
        Box::new(|s| s.wake_word = "Jarvis".into()),
        Box::new(|s| s.wake_sensitivity = "high".into()),
    ];
    for f in &weaker {
        let mut w = before.clone();
        f(&mut w);
        assert_eq!(weakens_safety(&before, &w), Some("the wake word"), "{w:?}");
        h.act(UiAction::SaveSettings { settings: w });
        assert_eq!(h.ctl.settings(), &before);
    }
    assert!(h.ctl.view().notices.iter().any(|n| n.contains("the wake word")));

    let on = Settings { wake_on: true, wake_sensitivity: "high".into(), ..accepted() };
    let mut h = Harness::connected(on.clone());
    h.event(task(1, "active", "read the page"));
    let calmer = Settings { wake_sensitivity: "low".into(), ..on.clone() };
    assert_eq!(weakens_safety(&on, &calmer), None);
    h.act(UiAction::SaveSettings { settings: calmer.clone() });
    assert_eq!(h.ctl.settings().wake_sensitivity, "low");
    let off = Settings { wake_on: false, ..calmer.clone() };
    h.act(UiAction::SaveSettings { settings: off });
    assert!(!h.ctl.settings().wake_on, "off never waits");
    // Spaces around the same name are no new name.
    let same = Settings { wake_word: format!("  {}  ", on.wake_word), ..on.clone() };
    assert_eq!(weakens_safety(&on, &same), None);
}

fn command(id: &str, line: &str) -> SessionEvent {
    SessionEvent::Command {
        cmd: WireCommand {
            cmd_id: id.into(),
            line: line.into(),
            seq: None,
            frame_seq: None,
            mode: None,
            target: None,
            element: None,
        },
        at: None,
        mapping: None,
    }
}

/// S7g: while the answer is being typed into the user's app, keys and
/// safety settings stay as they are.
#[test]
fn inserting_the_answer_counts_as_busy() {
    let mut h = Harness::connected(accepted());
    h.event(task(1, "active", "write a reply"));
    h.event(SessionEvent::Say("Dear Sir".into()));
    h.event(task(1, "done", "write a reply"));
    assert!(!h.ctl.busy());
    h.act(UiAction::InsertAnswer);
    assert!(h.ctl.busy(), "the insert is queued");
    std::thread::sleep(std::time::Duration::from_millis(400));
    h.ctl.tick();
    assert!(h.sent().iter().any(|i| matches!(i, Inbound::InsertAnswer(_))));
    assert!(h.ctl.busy(), "the insert runs");
    h.act(UiAction::SaveKey { env: "OPENAI_API_KEY".into(), value: "x".into() });
    assert!(h.rec.borrow().keys.is_empty());
    h.event(command("i1", "type \"Dear Sir\""));
    assert!(h.ctl.busy());
    h.event(SessionEvent::CommandDone { cmd_id: "i1".into(), ok: true, error: None });
    assert!(!h.ctl.busy(), "the insert is done");
}

/// S7g: commands from outside a task (an MCP client's `act`) make the app
/// busy while they run and for a short while after the last one.
#[test]
fn commands_outside_a_task_count_as_busy() {
    let mut h = Harness::connected(accepted());
    assert!(!h.ctl.busy());
    h.event(command("m1", "click 10 20"));
    assert!(h.ctl.busy());
    let mut s = h.ctl.settings().clone();
    s.confirm_risky = false;
    h.act(UiAction::SaveSettings { settings: s });
    assert!(h.ctl.settings().confirm_risky);
    h.event(SessionEvent::CommandDone { cmd_id: "m1".into(), ok: true, error: None });
    assert!(h.ctl.busy(), "the next act may follow");
    // The session ends: nothing of it runs any more.
    h.event(SessionEvent::Closed);
    assert!(!h.ctl.busy());
}

#[test]
fn the_act_window_and_stuck_commands_expire() {
    let t0 = std::time::Instant::now();
    assert!(within(Some(t0), t0 + ACT_QUIET / 2, ACT_QUIET));
    assert!(!within(Some(t0), t0 + ACT_QUIET * 2, ACT_QUIET));
    assert!(!within(None, t0, ACT_QUIET));
    assert!(ACT_STUCK > ACT_QUIET);
}

/// S15: a huge `say` is kept, shown, spoken and saved at 4000 characters.
#[test]
fn a_huge_answer_is_clamped_where_it_is_stored() {
    let mut h = Harness::connected(accepted());
    h.event(task(1, "active", "write"));
    h.event(SessionEvent::Say(format!("{}{}", "\u{0436}".repeat(500_000), "end")));
    let a = h.ctl.view().answer.clone().unwrap();
    assert!(a.chars().count() <= MAX_ANSWER_CHARS);
    assert!(a.starts_with("\u{0436}\u{0436}"));
    assert!(a.contains("500003 characters") || a.contains("characters not shown"), "{}", &a[a.len() - 60..]);
    assert_eq!(clamp_answer(&a), a, "clamping twice changes nothing");
    assert_eq!(clamp_answer("short"), "short");
    h.event(task(1, "done", "write"));
    h.ctl.flush_history();
    let hist = crate::history::History::load_from(&h.local);
    assert!(hist.items()[0].answer.as_ref().unwrap().chars().count() <= MAX_ANSWER_CHARS);
}

/// S7b: a brain the app did not start has no owner proof: the panel says
/// so plainly for as long as it is connected.
#[test]
fn a_brain_the_app_did_not_start_is_shown_as_not_verified() {
    let mut s = accepted();
    s.auto_start_brain = false;
    let mut h = harness_with(s);
    h.ctl.start();
    let generation = h.last_ensure_gen();
    h.internal
        .send(Internal::Brain {
            generation,
            view: BrainView { state: BrainState::Ready, detail: None },
            done: Some(BrainDone { owned: false, target: Ok(None) }),
        })
        .unwrap();
    h.ctl.tick();
    h.event(SessionEvent::Connected(created()));
    let v = h.ctl.view();
    assert_eq!(v.brain.state, BrainState::Ready);
    assert!(v.brain_unverified);
    assert_eq!(v.brain.detail.as_deref(), Some(BRAIN_NOT_VERIFIED));

    // The app's own brain proves itself: no warning.
    let mut h = Harness::connected(accepted());
    assert!(!h.ctl.view().brain_unverified);
    assert_eq!(h.ctl.view().brain.detail, None);
    h.act(UiAction::Ask { text: "x".into() });
    assert!(!h.ctl.view().brain_unverified);
}

// ------------------------------------------------------------------ wake word

fn wake_on() -> Settings {
    Settings {
        wake_on: true,
        ..accepted()
    }
}

fn wake_start(word: &str) -> Inbound {
    Inbound::WakeStart {
        words: vec![word.into()],
        sensitivity: WakeSensitivity::Normal,
    }
}

impl Harness {
    /// Connected with the wake word on and its model here: listening for the name.
    fn listening_for_name(settings: Settings) -> Harness {
        let mut h = Harness::connected(settings);
        h.internal
            .send(Internal::Speech(SpeechMsg::WakeStatus { ready: true, problem: None }))
            .unwrap();
        h.ctl.tick();
        assert_eq!(h.sent(), vec![wake_start("Heffy")], "wake.start before any audio");
        assert_eq!(h.rec.borrow().mic_starts, 0, "the microphone waits for the brain's answer (S20)");
        h.brain_listens("Heffy");
        assert_eq!(h.rec.borrow().mic_starts, 1);
        h
    }

    /// The brain's wake.state {on: true} for `word`.
    fn brain_listens(&mut self, word: &str) {
        self.event(SessionEvent::WakeState(WakeState {
            on: true,
            word: Some(word.into()),
            heard_as: Some(vec!["HEH-fee".into()]),
            error: None,
        }));
    }

    fn chunk(&self, b: u8) {
        (lock(&self.mic.1).as_mut().unwrap())(vec![b; 4]);
    }
}

#[test]
fn the_wake_word_is_off_by_default_and_always_offered_to_the_brain() {
    let mut h = Harness::connected(accepted());
    let (caps, _) = h.rec.borrow().plans.last().cloned().unwrap();
    assert!(caps.contains(&"wake".to_string()), "{caps:?}");
    h.internal
        .send(Internal::Speech(SpeechMsg::WakeStatus { ready: true, problem: None }))
        .unwrap();
    h.ctl.tick();
    assert!(h.sent().is_empty(), "off: no wake.start");
    assert_eq!(h.rec.borrow().mic_starts, 0, "off: the microphone stays closed");
}

#[test]
fn listening_for_the_name_shows_and_the_talk_key_takes_the_microphone() {
    let mut h = Harness::listening_for_name(wake_on());
    assert!(h.ctl.view().wake.listening);
    assert_eq!(h.ctl.view().wake.heard_as, ["HEH-fee"]);
    assert!(h.overlay().contains(&OverlayCmd::Wake { on: true }));
    assert_eq!(h.ctl.view().buddy, BuddyState::Idle, "the companion rests while it waits for its name");
    h.chunk(1);
    assert_eq!(h.sent(), vec![Inbound::Audio(vec![1; 4])]);

    // Ctrl+Space: the wake stream ends first, then push to talk as before.
    h.act(UiAction::TalkDown);
    assert_eq!(
        h.sent(),
        vec![Inbound::Audio(vec![9; 10]), Inbound::WakeStop, Inbound::Resume],
        "wake.stop before the talk key's audio"
    );
    assert_eq!(h.rec.borrow().mic_starts, 2);
    assert!(!h.ctl.view().wake.listening && h.overlay().contains(&OverlayCmd::Wake { on: false }));
    h.act(UiAction::TalkUp);
    let sent = h.sent();
    assert!(matches!(sent[1], Inbound::AudioEnd { .. }), "{sent:?}");
    assert_eq!(sent[2], wake_start("Heffy"), "listening for the name again after the request");
    assert_eq!(h.rec.borrow().mic_starts, 2, "once the brain answers");
    h.brain_listens("Heffy");
    assert_eq!(h.rec.borrow().mic_starts, 3);
}

#[test]
fn the_name_heard_listens_like_the_talk_key_then_thinks() {
    let mut s = wake_on();
    s.voice_on = true;
    let mut h = Harness::listening_for_name(s);
    let stops = h.rec.borrow().speech_stops;
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
    assert_eq!(h.rec.borrow().speech_stops, stops + 1, "Heffy goes quiet");
    assert_eq!(h.rec.borrow().chimes, 1, "the soft sound is on by default");
    assert!(h.sent().is_empty(), "a detection clears no stop (S19)");
    assert_eq!(h.ctl.view().buddy, BuddyState::Listening);
    assert!(h.ctl.view().wake.heard);
    h.event(SessionEvent::Label(LabelUpdated { label: "Listening".into(), detail: None }));
    assert_eq!(h.ctl.view().buddy, BuddyState::Listening, "the brain's label agrees now");
    h.event(SessionEvent::WakeEnded(WakeEnded { heard: true }));
    assert_eq!(h.ctl.view().buddy, BuddyState::Thinking);
    assert!(!h.ctl.view().wake.heard && h.ctl.view().wake.listening);

    // Nothing said after the name: back to rest. No chime when it is off.
    let mut s = h.ctl.settings().clone();
    s.wake_chime = false;
    h.act(UiAction::SaveSettings { settings: s });
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 2.0 }));
    h.event(SessionEvent::WakeEnded(WakeEnded { heard: false }));
    assert_eq!(h.rec.borrow().chimes, 1);
    assert_eq!(h.ctl.view().buddy, BuddyState::Idle);
}

#[test]
fn a_reply_being_spoken_pauses_listening_for_the_name() {
    let mut s = wake_on();
    s.voice_on = true;
    let mut h = Harness::listening_for_name(s);
    h.event(SessionEvent::Say("Opening the browser".into()));
    h.chunk(1);
    assert!(h.sent().is_empty(), "Heffy does not hear itself say its name");
    h.rec.borrow_mut().speaking = true;
    std::thread::sleep(std::time::Duration::from_millis(1600));
    h.ctl.tick();
    h.chunk(2);
    let audio = |h: &Harness| -> Vec<Inbound> { h.sent().into_iter().filter(|m| matches!(m, Inbound::Audio(_))).collect() };
    assert!(audio(&h).is_empty(), "still speaking");
    h.rec.borrow_mut().speaking = false;
    h.ctl.tick();
    std::thread::sleep(std::time::Duration::from_millis(450));
    h.ctl.tick();
    h.chunk(3);
    assert_eq!(audio(&h), vec![Inbound::Audio(vec![3; 4])], "after the voice and its short tail");
}

#[test]
fn a_new_name_applies_live_and_a_refusal_is_not_repeated() {
    let mut h = Harness::listening_for_name(wake_on());
    let mut s = h.ctl.settings().clone();
    s.wake_word = "Jarvis".into();
    h.act(UiAction::SaveSettings { settings: s.clone() });
    assert_eq!(h.sent(), vec![wake_start("Jarvis")]);
    assert_eq!(h.rec.borrow().mic_starts, 1, "the same stream, a new detector");

    h.event(SessionEvent::WakeState(WakeState {
        on: false,
        word: None,
        heard_as: None,
        error: Some("The model cannot spell it.".into()),
    }));
    assert_eq!(h.sent(), vec![Inbound::Audio(vec![9; 10]), Inbound::WakeStop]);
    assert_eq!(h.ctl.view().wake.error.as_deref(), Some("The model cannot spell it."));
    assert!(h.ctl.view().notices.iter().any(|n| n.contains("cannot listen for its name")));
    h.ctl.tick();
    assert!(h.sent().is_empty(), "not asked again with the same name");
    assert_eq!(h.rec.borrow().mic_starts, 1);
    // A name that is not valid is never sent.
    s.wake_word = "R2".into();
    h.act(UiAction::SaveSettings { settings: s.clone() });
    assert!(h.sent().is_empty());
    s.wake_word = "Heffy".into();
    h.act(UiAction::SaveSettings { settings: s });
    assert_eq!(h.sent(), vec![wake_start("Heffy")]);
}

#[test]
fn turning_the_wake_word_on_fetches_its_model_once() {
    let mut h = Harness::connected(accepted());
    h.internal
        .send(Internal::Speech(SpeechMsg::WakeStatus { ready: false, problem: None }))
        .unwrap();
    h.ctl.tick();
    let mut s = h.ctl.settings().clone();
    s.wake_on = true;
    h.act(UiAction::SaveSettings { settings: s });
    assert_eq!(h.rec.borrow().speech.last(), Some(&SpeechReq::Install(WAKE_MODEL.into())));
    assert!(h.sent().is_empty(), "no stream without the model");
    h.internal.send(Internal::Speech(SpeechMsg::Installed { spec: WAKE_MODEL.into() })).unwrap();
    h.ctl.tick();
    assert_eq!(h.sent(), vec![wake_start("Heffy")]);
    assert!(!h.ctl.settings().voice_local, "the wake model does not switch speech-to-text");

    // Removing it turns listening off.
    h.act(UiAction::RemoveSpeechModel { spec: WAKE_MODEL.into() });
    assert!(!h.ctl.settings().wake_on);
    assert!(h.sent().contains(&Inbound::WakeStop));
    assert_eq!(h.rec.borrow().speech.last(), Some(&SpeechReq::Remove(WAKE_MODEL.into())));
}

#[test]
fn live_and_a_lost_brain_close_the_wake_stream() {
    let mut h = Harness::listening_for_name(wake_on());
    h.act(UiAction::Live { on: true });
    let sent = h.sent();
    let stop = sent.iter().position(|m| *m == Inbound::WakeStop).expect("wake.stop");
    let live = sent.iter().position(|m| matches!(m, Inbound::LiveStart { .. })).expect("live.start");
    assert!(stop < live, "{sent:?}");
    h.act(UiAction::Live { on: false });
    assert!(h.sent().contains(&wake_start("Heffy")));
    h.event(SessionEvent::Disconnected { reason: "gone".into(), retry_in: None });
    assert!(h.sent().contains(&Inbound::WakeStop));
    assert!(!h.ctl.view().wake.listening);
    let stops = h.rec.borrow().mic_stops;
    h.ctl.tick();
    assert_eq!(h.rec.borrow().mic_stops, stops, "closed once");
}

// ------------------------------------------------------------------ S20: the microphone follows the brain's answer

/// S20: a brain that does not say it listens for a name (older, or started
/// by hand) gets no wake.start and no wake stream, and Settings says why. A
/// brain that does is asked when it connects.
#[test]
fn a_brain_without_the_wake_capability_gets_no_wake_stream() {
    let mut h = harness_with(wake_on());
    h.ctl.start();
    h.brain_ready();
    h.event(SessionEvent::Connected(SessionCreated { wake: None, ..created() }));
    h.internal
        .send(Internal::Speech(SpeechMsg::WakeStatus { ready: true, problem: None }))
        .unwrap();
    h.ctl.tick();
    assert!(!h.sent().iter().any(|m| matches!(m, Inbound::WakeStart { .. })));
    assert_eq!(h.rec.borrow().mic_starts, 0);
    let error = h.ctl.view().wake.error.clone().unwrap_or_default();
    assert!(error.contains("does not listen for a name"), "{error}");

    h.event(SessionEvent::Connected(created()));
    h.ctl.tick();
    assert!(h.sent().contains(&wake_start("Heffy")));
    assert_eq!(h.ctl.view().wake.error, None);
}

/// S20: wake.start goes out first; the microphone opens (and the panel, the
/// tray and the companion say it listens) only when the brain answers
/// wake.state {on: true} for that very name.
#[test]
fn the_microphone_opens_only_after_the_brain_listens_for_that_name() {
    let mut h = Harness::connected(wake_on());
    h.internal
        .send(Internal::Speech(SpeechMsg::WakeStatus { ready: true, problem: None }))
        .unwrap();
    h.ctl.tick();
    assert_eq!(h.sent(), vec![wake_start("Heffy")]);
    h.ctl.tick();
    assert!(h.sent().is_empty(), "asked once");
    assert_eq!(h.rec.borrow().mic_starts, 0);
    assert!(!h.ctl.view().wake.listening);
    h.overlay();

    h.brain_listens("Jarvis");
    assert_eq!(h.rec.borrow().mic_starts, 0, "an answer for another name is not the answer");
    assert!(!h.ctl.view().wake.listening);

    h.brain_listens("Heffy");
    assert_eq!(h.rec.borrow().mic_starts, 1);
    assert_eq!(h.rec.borrow().sound_starts, 1);
    assert!(h.ctl.view().wake.listening);
    assert!(h.overlay().contains(&OverlayCmd::Wake { on: true }));
}

/// S20: no answer in time closes everything (wake.stop, nothing opened,
/// the reason in Settings) and the same name is not asked again by itself;
/// a late answer opens nothing.
#[test]
fn no_answer_from_the_brain_in_time_closes_everything() {
    let mut h = Harness::connected(wake_on());
    h.ctl.set_wake_answer_wait(std::time::Duration::from_millis(50));
    h.internal
        .send(Internal::Speech(SpeechMsg::WakeStatus { ready: true, problem: None }))
        .unwrap();
    h.ctl.tick();
    assert_eq!(h.sent(), vec![wake_start("Heffy")]);
    std::thread::sleep(std::time::Duration::from_millis(80));
    h.ctl.tick();
    assert_eq!(h.sent(), vec![Inbound::WakeStop]);
    let error = h.ctl.view().wake.error.clone().unwrap_or_default();
    assert!(error.contains("did not start listening"), "{error}");
    h.ctl.tick();
    assert!(h.sent().is_empty(), "not asked again with the same name");
    h.brain_listens("Heffy");
    assert_eq!(h.rec.borrow().mic_starts, 0, "a late answer opens nothing");
    assert!(!h.ctl.view().wake.listening);
}

/// S20: the brain turning listening off (an error, or off unasked) closes
/// the microphone; the indicator goes with it.
#[test]
fn the_brain_turning_listening_off_closes_the_microphone() {
    let mut h = Harness::listening_for_name(wake_on());
    h.sent();
    let stops = h.rec.borrow().mic_stops;
    h.event(SessionEvent::WakeState(WakeState { on: false, word: None, heard_as: None, error: None }));
    assert_eq!(h.rec.borrow().mic_stops, stops + 1, "the microphone closes");
    assert!(!h.ctl.view().wake.listening);
    assert!(h.overlay().contains(&OverlayCmd::Wake { on: false }));
}

// ------------------------------------------------------------------ S21: when not to listen

/// S21: while Windows is locked, the session disconnected or the secure
/// desktop up, the microphone is closed for the name (a request being said
/// is dropped); it is asked again when the person is back.
#[test]
fn no_listening_while_windows_is_locked() {
    let mut h = Harness::listening_for_name(wake_on());
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
    h.sent();
    let stops = h.rec.borrow().mic_stops;
    h.rec.borrow_mut().away = true;
    h.ctl.tick();
    assert!(h.sent().contains(&Inbound::WakeStop), "the request being said is dropped");
    assert_eq!(h.rec.borrow().mic_stops, stops + 1);
    assert!(!h.ctl.view().wake.listening && !h.ctl.view().wake.heard);
    assert!(h.ctl.view().wake.paused, "Settings says why");
    h.ctl.tick();
    assert!(h.sent().is_empty(), "nothing asked while away");
    assert_eq!(h.rec.borrow().mic_starts, 1);

    h.rec.borrow_mut().away = false;
    h.ctl.tick();
    assert_eq!(h.sent(), vec![wake_start("Heffy")]);
    assert!(!h.ctl.view().wake.paused);
    h.brain_listens("Heffy");
    assert_eq!(h.rec.borrow().mic_starts, 2);
}

/// GLM W5, the app's half: a brain that never ends the request (an older
/// brain whose detector was swapped mid-request, or one that hangs) cannot
/// leave the app "heard" for good, deaf to the name and deferring a new one.
/// Past the longest request a brain records, it ends as heard nothing.
#[test]
fn a_request_the_brain_never_ends_does_not_stick() {
    let mut h = Harness::listening_for_name(wake_on());
    h.ctl.set_wake_heard_max(std::time::Duration::from_millis(50));
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
    assert!(h.ctl.view().wake.heard);
    h.sent();
    h.ctl.tick();
    assert!(h.ctl.view().wake.heard, "not before the time is up");
    std::thread::sleep(std::time::Duration::from_millis(80));
    h.ctl.tick();
    assert!(!h.ctl.view().wake.heard);
    let sent = h.sent();
    assert!(!sent.iter().any(|m| matches!(m, Inbound::WakeSound(_) | Inbound::Resume)), "{sent:?}");
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 9.0 }));
    assert!(h.ctl.view().wake.heard, "the name is heard again");
}

/// S21 (F10, GLM W4): Heffy's own voice is muted for the request being said
/// as well as for the name, for as long as the speech port says a line is
/// queued, rendering or playing, and a moment after; a reply that arrives
/// while the request is said is shown, not spoken.
#[test]
fn heffys_voice_is_muted_while_a_request_is_said_too() {
    let mut s = wake_on();
    s.voice_on = true;
    let mut h = Harness::listening_for_name(s);
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
    h.sent();
    h.chunk(1);
    assert_eq!(h.sent(), vec![Inbound::Audio(vec![1; 4])], "the request is heard");

    h.event(SessionEvent::Say("Opening the page".into()));
    assert!(h.rec.borrow().spoken.is_empty(), "not spoken over the request");
    assert_eq!(h.ctl.view().answer.as_deref(), Some("Opening the page"));

    // Speech still playing (a line from before, a slow stop): muted.
    h.rec.borrow_mut().speaking = true;
    h.ctl.tick();
    h.chunk(2);
    assert!(h.sent().is_empty(), "Heffy's voice is not recorded as the request");
    h.rec.borrow_mut().speaking = false;
    h.ctl.tick();
    h.chunk(3);
    assert!(h.sent().is_empty(), "a moment after it ends, still muted");
    std::thread::sleep(std::time::Duration::from_millis(500));
    h.ctl.tick();
    h.chunk(4);
    let audio: Vec<Inbound> = h.sent().into_iter().filter(|m| matches!(m, Inbound::Audio(_))).collect();
    assert_eq!(audio, vec![Inbound::Audio(vec![4; 4])]);
}

// ------------------------------------------------------------------ S22: where the audio after the name goes

/// S22: with the wake word on, Settings names who gets the audio after the
/// name, says plainly when it goes over the internet, and offers the speech
/// model on this PC when one is installed.
#[test]
fn settings_name_who_gets_the_audio_after_the_name() {
    let mut h = Harness::connected(wake_on());
    h.ctl.tick();
    let w = h.ctl.view().wake.clone();
    assert!(w.cloud, "the default is a cloud service");
    assert!(w.audio_to.contains("OpenAI (gpt-4o-mini-transcribe)") && w.audio_to.contains("over the internet"), "{}", w.audio_to);
    assert!(w.audio_to.contains("video or a call"), "{}", w.audio_to);
    assert_eq!(w.local_offer, None, "nothing installed to offer");

    h.internal
        .send(Internal::Speech(SpeechMsg::Status { ready: vec!["parakeet:v3".into()], problem: None }))
        .unwrap();
    h.ctl.tick();
    assert_eq!(h.ctl.view().wake.local_offer.as_deref(), Some("parakeet:v3"));

    let mut s = h.ctl.settings().clone();
    s.voice_local = true;
    s.speech_model = Some("parakeet:v3".into());
    h.act(UiAction::SaveSettings { settings: s });
    let w = h.ctl.view().wake.clone();
    assert!(!w.cloud && w.audio_to.contains("on this PC") && w.audio_to.contains("Parakeet v3"), "{}", w.audio_to);
    assert_eq!(w.local_offer, None);

    // Off: nothing to say.
    let mut s = h.ctl.settings().clone();
    s.wake_on = false;
    h.act(UiAction::SaveSettings { settings: s });
    assert!(h.ctl.view().wake.audio_to.is_empty());
}

// ------------------------------------------------------------------ S24: names and retries

/// S24: a name with no vowel cannot be heard ("Ъъ", "Hmm"): refused in the
/// app as in the brain, so no wake.start goes out for it.
#[test]
fn a_name_without_a_vowel_is_refused() {
    for bad in ["\u{042A}\u{044A}\u{044A}", "Hmm", "Brr-zzt"] {
        assert!(crate::contracts::check_wake_word(bad).unwrap_err().contains("vowel"), "{bad}");
    }
    for good in ["Heffy", "Nyx", "\u{0425}\u{0435}\u{0444}\u{0444}\u{0438}", "Hey Nova"] {
        assert!(crate::contracts::check_wake_word(good).is_ok(), "{good}");
    }
    let mut h = Harness::listening_for_name(wake_on());
    let mut s = h.ctl.settings().clone();
    s.wake_word = "\u{042A}\u{044A}\u{044A}".into();
    h.act(UiAction::SaveSettings { settings: s });
    assert!(!h.sent().iter().any(|m| matches!(m, Inbound::WakeStart { .. })));
}

/// S24 (GLM W3): two letters or only everyday words ("ok", "Hey you",
/// "привет") would wake Heffy on ordinary speech: refused like the brain does.
#[test]
fn a_short_or_everyday_name_is_refused() {
    for short in ["ok", "hi", "\u{0434}\u{0430}"] {
        assert!(crate::contracts::check_wake_word(short).unwrap_err().contains("3 to 20"), "{short}");
    }
    for common in ["Okay", "Hey-you", "STOP", "\u{041F}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}", "\u{0435}\u{0449}\u{0451}"] {
        assert!(crate::contracts::check_wake_word(common).unwrap_err().contains("everyday"), "{common}");
    }
    assert!(crate::contracts::check_wake_word("Hey Heffy").is_ok());
    let mut h = Harness::listening_for_name(wake_on());
    let mut s = h.ctl.settings().clone();
    s.wake_word = "Hello".into();
    h.act(UiAction::SaveSettings { settings: s });
    assert!(!h.sent().iter().any(|m| matches!(m, Inbound::WakeStart { .. })));
}

/// S24: when the microphone could not be opened, Settings says why, and
/// turning the switch off and on tries again (it is not stuck refused).
#[test]
fn turning_the_wake_word_off_and_on_tries_again_after_a_failure() {
    let mut h = Harness::connected(wake_on());
    h.rec.borrow_mut().mic_fail = Some("The device is in use by another app.".into());
    h.internal
        .send(Internal::Speech(SpeechMsg::WakeStatus { ready: true, problem: None }))
        .unwrap();
    h.ctl.tick();
    assert_eq!(h.sent(), vec![wake_start("Heffy")]);
    h.brain_listens("Heffy");
    assert_eq!(h.sent(), vec![Inbound::WakeStop]);
    let error = h.ctl.view().wake.error.clone().unwrap_or_default();
    assert!(error.contains("in use by another app"), "{error}");
    h.ctl.tick();
    assert!(h.sent().is_empty(), "not retried by itself");

    h.rec.borrow_mut().mic_fail = None;
    let mut s = h.ctl.settings().clone();
    s.wake_on = false;
    h.act(UiAction::SaveSettings { settings: s.clone() });
    s.wake_on = true;
    h.act(UiAction::SaveSettings { settings: s });
    assert_eq!(h.sent(), vec![wake_start("Heffy")], "off and on asks again");
    assert_eq!(h.ctl.view().wake.error, None);
    h.brain_listens("Heffy");
    assert_eq!(h.rec.borrow().mic_starts, 1);
    assert!(h.ctl.view().wake.listening);
}

// ------------------------------------------------------------------ S17: a heard request is not a key

impl Harness {
    /// The name, then a request that ended (`heard`): what went to the brain.
    fn hear_request(&mut self) -> Vec<Inbound> {
        self.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
        self.sent();
        self.event(SessionEvent::WakeEnded(WakeEnded { heard: true }));
        self.sent()
    }
}

/// S17: with the request, the app tells the brain whether this computer was
/// playing sound while the name and the request were heard. A meter that
/// has not read the whole time, or cannot read, is "unknown", never "silent".
#[test]
fn a_heard_request_says_whether_this_computer_played_sound() {
    use freefall_client_core::protocol::Sound;
    let mut h = Harness::listening_for_name(wake_on());
    assert_eq!(h.rec.borrow().sound_starts, 1, "the meter runs with the wake stream");

    h.rec.borrow_mut().sound_peak = Some(0.0);
    assert!(h.hear_request().contains(&Inbound::WakeSound(Sound::Silent)));
    h.rec.borrow_mut().sound_peak = Some(0.3);
    assert!(h.hear_request().contains(&Inbound::WakeSound(Sound::Playing)));
    h.rec.borrow_mut().sound_peak = None;
    assert!(h.hear_request().contains(&Inbound::WakeSound(Sound::Unknown)));
    // Nothing said after the name: nothing to report.
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
    h.sent();
    h.event(SessionEvent::WakeEnded(WakeEnded { heard: false }));
    assert!(!h.sent().iter().any(|m| matches!(m, Inbound::WakeSound(_))));

    // The stream closes: so does the meter.
    let mut s = h.ctl.settings().clone();
    s.wake_on = false;
    h.act(UiAction::SaveSettings { settings: s });
    assert_eq!(h.rec.borrow().sound_stops, 1);
}

/// S17: Heffy's own voice is not other sound. While the stream is muted for
/// a reply, the output meter does not count; the rest of the time it does.
#[test]
fn heffys_own_voice_while_muted_is_not_counted_as_playing() {
    use freefall_client_core::protocol::Sound;
    let mut s = wake_on();
    s.voice_on = true;
    let mut h = Harness::listening_for_name(s);
    h.rec.borrow_mut().sound_peak = Some(0.5);
    h.rec.borrow_mut().speaking = true;
    h.event(SessionEvent::Say("Opening the browser".into()));
    // Still speaking: the detector hears nothing while muted, so a name
    // claimed now is dropped (S19).
    h.ctl.tick();
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
    assert!(!h.ctl.view().wake.heard);
    // Heffy is quiet again (and the reply's mute ran out): the playing
    // output from then on counts.
    h.rec.borrow_mut().speaking = false;
    h.ctl.tick();
    std::thread::sleep(std::time::Duration::from_millis(1600));
    h.ctl.tick();
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
    h.event(SessionEvent::WakeEnded(WakeEnded { heard: true }));
    let sent = h.sent();
    assert!(sent.contains(&Inbound::WakeSound(Sound::Playing)), "{sent:?}");
}

/// S17: the brain asks "Heard: ..." (confirm.request with wake). The pill and
/// the panel say what the app measured; only a real, settled yes answers,
/// and that yes clears a stop first (the person's own request).
#[test]
fn a_heard_request_is_asked_and_a_real_yes_resumes_first() {
    let mut h = Harness::listening_for_name(wake_on());
    h.rec.borrow_mut().sound_peak = Some(0.3);
    h.hear_request();
    h.event(SessionEvent::ConfirmAsk(ConfirmAsk {
        confirm_id: "w1".into(),
        cmd_id: None,
        summary: "Heard: open my mail".into(),
        seconds: 30.0,
        wake: true,
    }));
    let want = "Heard: open my mail (this computer was playing sound)";
    assert!(h.overlay().iter().any(|c| matches!(c, OverlayCmd::Confirm { summary, .. } if summary == want)));
    assert_eq!(h.ctl.view().confirm.clone().unwrap().summary, want);
    h.act(UiAction::ConfirmReply { id: "w1".into(), ok: true, injected: true });
    h.act(UiAction::ConfirmReply { id: "w1".into(), ok: true, injected: false });
    assert!(h.sent().is_empty(), "a posted click, or one too soon, starts nothing");
    std::thread::sleep(super::state::CONFIRM_SETTLE + std::time::Duration::from_millis(50));
    h.act(UiAction::ConfirmReply { id: "w1".into(), ok: true, injected: false });
    let sent: Vec<Inbound> = h.sent().into_iter().filter(|m| !matches!(m, Inbound::ClientState { .. })).collect();
    assert_eq!(sent, vec![Inbound::Resume, Inbound::Confirm { id: "w1".into(), ok: true }]);

    // A no is just a no.
    h.event(SessionEvent::ConfirmAsk(ConfirmAsk {
        confirm_id: "w2".into(),
        cmd_id: None,
        summary: "Heard: open my mail".into(),
        seconds: 30.0,
        wake: true,
    }));
    h.act(UiAction::ConfirmReply { id: "w2".into(), ok: false, injected: false });
    assert_eq!(h.confirms(), vec![Inbound::Confirm { id: "w2".into(), ok: false }]);
}

// ------------------------------------------------------------------ S19: only the app's own stream

/// S19: the app acts on the brain's wake events only while its own wake
/// stream is open for the name it sent and not muted for Heffy's voice.
/// Neither event clears the person's stop: a heard request does only once
/// it passed S17's rule, so a silent one resumes before its report goes out
/// (and a playing one waits for the real yes).
#[test]
fn wake_events_act_only_on_the_apps_own_stream_and_never_clear_a_stop() {
    use freefall_client_core::protocol::Sound;
    // Wake word off: a brain's detection and end do nothing at all.
    let mut h = Harness::connected(accepted());
    let stops = h.rec.borrow().speech_stops;
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
    h.event(SessionEvent::WakeEnded(WakeEnded { heard: true }));
    assert!(h.sent().is_empty(), "no resume, no sound report");
    assert_eq!(h.rec.borrow().speech_stops, stops, "Heffy is not silenced either");
    assert!(!h.ctl.view().wake.heard);
    assert_ne!(h.ctl.view().buddy, BuddyState::Listening);

    // Listening, stopped by the person.
    let mut h = Harness::listening_for_name(wake_on());
    h.act(UiAction::Stop);
    h.event(SessionEvent::Stopped);
    h.sent();
    h.rec.borrow_mut().sound_peak = Some(0.3);
    let sent = h.hear_request();
    assert_eq!(sent, vec![Inbound::WakeSound(Sound::Playing)], "a playing request does not resume");
    h.rec.borrow_mut().sound_peak = Some(0.0);
    let sent = h.hear_request();
    assert_eq!(
        sent,
        vec![Inbound::Resume, Inbound::WakeSound(Sound::Silent)],
        "a silent request passed the rule: it resumes, then reports"
    );

    // An end with no detection the app took is dropped.
    h.event(SessionEvent::WakeEnded(WakeEnded { heard: true }));
    assert!(h.sent().is_empty());

    // A detection of another name than the one the app sent is not its own
    // (an old detector, or a brain making it up).
    let mut s = h.ctl.settings().clone();
    s.wake_word = "Jarvis".into();
    h.act(UiAction::SaveSettings { settings: s });
    assert_eq!(h.sent(), vec![wake_start("Jarvis")]);
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "Heffy".into(), at: 1.0 }));
    assert!(!h.ctl.view().wake.heard);
    h.event(SessionEvent::WakeDetected(WakeDetected { word: "jarvis".into(), at: 1.0 }));
    assert!(h.ctl.view().wake.heard);
}

/// S17: a spoken stop always stops; the panel says so, and counts repeats.
#[test]
fn spoken_stops_are_shown_and_counted() {
    let mut h = Harness::listening_for_name(wake_on());
    let said = "Stopped: \u{201C}stop\u{201D} was heard after the name. This computer was playing sound at the time, so it may have come from a video or a call.";
    for _ in 0..3 {
        h.event(SessionEvent::Error { code: "wake_stop".into(), message: said.into() });
    }
    let notices = h.ctl.view().notices.clone();
    assert!(notices.iter().any(|n| n.starts_with(said)), "{notices:?}");
    assert!(notices.iter().any(|n| n.ends_with("That is 3 spoken stops in the last 10 minutes.")), "{notices:?}");
}

/// S17: History marks a task heard after the wake word, and Memory skips it.
#[test]
fn a_wake_task_is_marked_in_history_and_not_remembered() {
    let mut s = wake_on();
    s.memory_enabled = true;
    let mut h = Harness::listening_for_name(s);
    h.event(SessionEvent::Task(TaskUpdated {
        task_id: json!(7),
        state: "active".into(),
        title: "open the bank site".into(),
        notes: None,
        routine: None,
        origin: Some("wake".into()),
    }));
    h.ctl.flush_history();
    let hist = crate::history::History::load_from(&h.local);
    let item = hist.items().iter().find(|i| i.title == "open the bank site").expect("in History").clone();
    assert_eq!(item.origin.as_deref(), Some("wake"));
    assert!(!h.sent().iter().any(|m| matches!(m, Inbound::Memory(t) if t.contains("bank"))));
}
