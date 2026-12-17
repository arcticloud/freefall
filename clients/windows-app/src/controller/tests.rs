//! The state machine against fake ports: a session channel pair the test
//! plays the driver on, a brain worker the test answers, a recording mic.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use freefall_client_core::driver::{Inbound, OwnerSource};
use freefall_client_core::protocol::{
    ClockReport, LabelUpdated, NackScope, Point, SessionCreated, TaskUpdated, WireCommand,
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

struct Recorder {
    /// The safety settings' copy in "Credential Manager" (U3-2).
    safety: crate::seal::Stored,
    /// Writes of that copy.
    safety_writes: usize,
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
}

impl Default for Recorder {
    fn default() -> Self {
        Recorder {
            safety: crate::seal::Stored::Missing,
            safety_writes: 0,
            brain: Vec::new(),
            drivers: Vec::new(),
            mic_starts: 0,
            mic_stops: 0,
            spoken: Vec::new(),
            speech_stops: 0,
            keys: HashMap::new(),
            copied: Vec::new(),
            speech: Vec::new(),
            plans: Vec::new(),
        }
    }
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
    fn safety_read(&self) -> crate::seal::Stored {
        self.0.borrow().safety.clone()
    }
    fn safety_write(&mut self, s: &Settings) -> Result<(), String> {
        let mut r = self.0.borrow_mut();
        r.safety = crate::seal::Stored::Found(crate::seal::Safety::of(s).to_json());
        r.safety_writes += 1;
        Ok(())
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

/// A controller over settings the app saved itself: the file and the
/// protected copy agree.
fn harness_with(settings: Settings) -> Harness {
    let dir = crate::settings::temp_dir("controller");
    crate::settings::save_to(&dir, &settings).unwrap();
    let rec: Shared = Rc::default();
    rec.borrow_mut().safety = crate::seal::Stored::Found(crate::seal::Safety::of(&settings).to_json());
    harness_at(dir, rec)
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
    // U3-4: an early Yes starts the wait again, so a page cannot time a
    // burst of clicks to land just after the settle.
    std::thread::sleep(std::time::Duration::from_millis(800));
    h.act(UiAction::ConfirmReply {
        id: "c1".into(),
        ok: true,
        injected: false,
    });
    assert!(h.confirms().is_empty(), "1.3 s after the request but 0.8 s after an early Yes does not count");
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
            line: "scroll 400 300 0 3".into(),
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

/// S14c, U3-12: the agent turns "Ask before risky actions" off and Drive on
/// in settings.json behind the app's back (or puts an older copy back); the
/// next start keeps the values stored in Credential Manager, says which,
/// and writes the file back.
#[test]
fn safety_settings_edited_outside_the_app_come_back_at_start() {
    let h = Harness::connected(accepted());
    let mut s = h.ctl.settings().clone();
    s.provider = "openai:gpt-5.5".into();
    let mut h = h;
    h.act(UiAction::SaveSettings { settings: s });
    let file = h.dir.join(crate::settings::FILE);
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    // A restart with the file as the app wrote it: nothing changes.
    let again = harness_at(h.dir.clone(), h.rec.clone());
    assert_eq!(again.ctl.settings().provider, "openai:gpt-5.5");
    assert!(again.ctl.view().notices.is_empty(), "{:?}", again.ctl.view().notices);
    assert!(again.ctl.view().settings_ask.is_none());
    drop(again);
    // The edit: Notepad changes the values.
    let mut v = saved.clone();
    v["confirm_risky"] = false.into();
    v["drive_consent"] = true.into();
    v["mode"] = "drive".into();
    v["memory_enabled"] = false.into();
    v["voice_rate"] = 1.5.into();
    std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
    let after = harness_at(h.dir.clone(), h.rec.clone());
    let st = after.ctl.settings();
    assert!(st.confirm_risky && !st.drive_consent && st.mode == "dry-run", "{st:?}");
    assert!(st.memory_enabled, "the person's own value, not a default and not the file's");
    assert_eq!(st.provider, "openai:gpt-5.5", "the person's model stays");
    assert_eq!(st.voice_rate, 1.5, "not a safety field: kept");
    let n = after.ctl.view().notices.join("\n");
    assert!(n.contains("changed outside Heffy") && n.contains("Drive allowed") && n.contains("Ask before risky actions"), "{n}");
    let back: Settings = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(back.confirm_risky && !back.drive_consent, "the file is written back");
    // The next start is quiet.
    drop(after);
    let quiet = harness_at(h.dir.clone(), h.rec.clone());
    assert!(quiet.ctl.view().notices.is_empty());
}

/// U3-2, U3-5: with the protected copy removed (or edited by hand in
/// Credential Manager) Heffy does not trust the file: it runs with the
/// safer values, shares nothing, and asks; an answer counts only from a
/// real click, never while the agent acts, and is then stored.
#[test]
fn without_the_protected_copy_heffy_asks_and_only_a_real_click_answers() {
    for stored in [crate::seal::Stored::Missing, crate::seal::Stored::Failed("edited".into())] {
        let dir = crate::settings::temp_dir("controller-ask");
        let file_values = Settings {
            confirm_risky: false,
            drive_consent: true,
            mode: "drive".into(),
            provider: "openai:gpt-5.5".into(),
            memory_enabled: true,
            ..accepted()
        };
        crate::settings::save_to(&dir, &file_values).unwrap();
        let before = std::fs::read(dir.join(crate::settings::FILE)).unwrap();
        let rec: Shared = Rc::default();
        rec.borrow_mut().safety = stored.clone();
        let mut h = harness_at(dir.clone(), rec);
        let st = h.ctl.settings().clone();
        assert!(st.confirm_risky && !st.drive_consent && st.mode == "dry-run" && !st.memory_enabled, "{st:?}");
        assert!(!st.disclosure_accepted && st.provider.is_empty() && st.stt.is_empty());
        let ask = h.ctl.view().settings_ask.clone().expect("the question");
        assert!(ask.changes.iter().any(|(n, f, w)| n.contains("Ask before risky") && f == "off" && w == "on"), "{ask:?}");
        assert_eq!(h.rec.borrow().safety_writes, 0, "nothing stored before the answer");
        assert_eq!(std::fs::read(dir.join(crate::settings::FILE)).unwrap(), before, "a failed read rewrites nothing");
        h.ctl.start();
        assert!(h.ctl.take_effects().contains(&Effect::ShowPanel), "the question is shown");
        assert!(h.rec.borrow().drivers.is_empty(), "nothing connects");
        // A change in Settings meanwhile keeps the file's own safety values.
        let mut cosmetic = h.ctl.settings().clone();
        cosmetic.voice_rate = 1.3;
        h.act(UiAction::SaveSettings { settings: cosmetic });
        let on_disk: Settings = serde_json::from_slice(&std::fs::read(dir.join(crate::settings::FILE)).unwrap()).unwrap();
        assert_eq!(crate::seal::Safety::of(&on_disk), crate::seal::Safety::of(&file_values));
        assert_eq!(on_disk.voice_rate, 1.3);
        // A synthetic click does nothing.
        h.act(UiAction::SettingsAnswer { keep: true, injected: true });
        assert!(h.ctl.view().settings_ask.is_some() && h.ctl.settings().confirm_risky);
        // The real click keeps the file's values and stores them.
        h.act(UiAction::SettingsAnswer { keep: true, injected: false });
        assert!(h.ctl.view().settings_ask.is_none());
        assert!(!h.ctl.settings().confirm_risky && h.ctl.settings().mode == "drive" && h.ctl.settings().disclosure_accepted);
        assert_eq!(h.ctl.settings().voice_rate, 1.3);
        assert!(matches!(h.rec.borrow().safety, crate::seal::Stored::Found(_)));
        assert!(!h.rec.borrow().drivers.is_empty() || h.rec.borrow().brain.iter().any(|r| matches!(r, BrainReq::Ensure { .. })), "connects now");
        // The next start is quiet.
        let again = harness_at(dir.clone(), h.rec.clone());
        assert!(again.ctl.view().settings_ask.is_none() && !again.ctl.settings().confirm_risky);
    }
    // "Use the safer values" stores those.
    let dir = crate::settings::temp_dir("controller-ask-safe");
    crate::settings::save_to(&dir, &Settings { confirm_risky: false, ..accepted() }).unwrap();
    let mut h = harness_at(dir.clone(), Rc::default());
    h.act(UiAction::SettingsAnswer { keep: false, injected: false });
    assert!(h.ctl.view().settings_ask.is_none() && h.ctl.settings().confirm_risky);
    let again = harness_at(dir, h.rec.clone());
    assert!(again.ctl.settings().confirm_risky && !again.ctl.settings().memory_enabled);
}

/// A first start (no file) asks nothing and stores the defaults.
#[test]
fn a_first_start_asks_nothing() {
    let dir = crate::settings::temp_dir("controller-first");
    let h = harness_at(dir, Rc::default());
    assert!(h.ctl.view().settings_ask.is_none());
    assert_eq!(h.ctl.settings(), &Settings::default());
    assert_eq!(h.rec.borrow().safety_writes, 1);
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

/// U3-15: text a peer sends into the view is bounded.
#[test]
fn brain_text_in_the_view_is_bounded() {
    let mut h = Harness::connected(accepted());
    let huge = "x".repeat(100_000);
    h.event(SessionEvent::Error {
        code: "e".into(),
        message: huge.clone(),
    });
    assert!(h.ctl.view().notices.iter().all(|n| n.chars().count() <= 500));
    h.event(SessionEvent::Disconnected {
        reason: huge,
        retry_in: None,
    });
    let d = h.ctl.view().brain.detail.clone().unwrap_or_default();
    assert!(d.chars().count() < 400, "{}", d.len());
}

/// U3-10: the panel's card counts its settle from when it became visible,
/// not from when the request came.
#[test]
fn the_panel_card_settles_from_when_it_is_shown() {
    let mut h = Harness::connected(accepted());
    h.event(SessionEvent::ConfirmAsk(ConfirmAsk {
        confirm_id: "c1".into(),
        cmd_id: None,
        summary: "Send the email".into(),
        seconds: 30.0,
    }));
    std::thread::sleep(super::state::CONFIRM_SETTLE + std::time::Duration::from_millis(50));
    h.act(UiAction::ConfirmShown { id: "c1".into() });
    let yes = UiAction::ConfirmReply {
        id: "c1".into(),
        ok: true,
        injected: false,
    };
    h.act(yes.clone());
    assert!(h.confirms().is_empty(), "a Yes right after the panel opened does not count");
    h.act(UiAction::ConfirmShown { id: "other".into() });
    std::thread::sleep(super::state::CONFIRM_SETTLE + std::time::Duration::from_millis(50));
    h.act(yes);
    assert_eq!(h.confirms(), vec![Inbound::Confirm { id: "c1".into(), ok: true }]);
}

/// U3-8: with the companion hidden the question still goes to the overlay
/// (which draws the pill whatever `Show` says) and to the panel.
#[test]
fn a_hidden_companion_still_gets_the_question() {
    let mut h = Harness::connected(accepted());
    let mut s = h.ctl.settings().clone();
    s.show_buddy = false;
    h.act(UiAction::SaveSettings { settings: s });
    assert!(h.overlay().contains(&OverlayCmd::Show { visible: false }));
    h.event(SessionEvent::ConfirmAsk(ConfirmAsk {
        confirm_id: "c1".into(),
        cmd_id: None,
        summary: "Send the email".into(),
        seconds: 8.0,
    }));
    assert!(h.overlay().contains(&OverlayCmd::Confirm {
        id: "c1".into(),
        summary: "Send the email".into(),
        seconds: 8.0
    }));
    assert!(h.ctl.view().confirm.is_some());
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
        Box::new(|s| s.launch_at_login = true),
        Box::new(|s| s.countdown = 3.0),
        // U3-13: spoken replies to a cloud voice, the companion hidden,
        // drawings on, another microphone or talk key.
        Box::new(|s| {
            s.voice_on = true;
            s.voice_engine = "openai".into()
        }),
        Box::new(|s| s.show_buddy = false),
        Box::new(|s| s.microphone_id = Some("other".into())),
        Box::new(|s| s.talk_shortcut = crate::contracts::Shortcut::CTRL_SHIFT_SPACE),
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
