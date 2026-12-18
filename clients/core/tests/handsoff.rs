//! Acting without the person's pointer, the local target check and the
//! numbers, against a scripted brain with the fake backends. Nothing on
//! this machine is captured or touched.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use freefall_client_core::controls::{ActiveControls, Control};
use freefall_client_core::fakes::{self, FakeHandles};
use freefall_client_core::privacy::{CaptureScope, TargetBinding};
use freefall_client_core::protocol::*;
use freefall_client_core::safety::{UserEvent, UserEventKind};
use freefall_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
use freefall_client_core::{Client, ClientConfig, SessionEvent};
use serde_json::{Value, json};

const T: Duration = Duration::from_millis(200);
const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};

struct Brain(MemTransport);

impl Brain {
    fn say(&mut self, kind: &str, data: Value) {
        let env = json!({"type": kind, "id": "evt_b", "session": "s_1", "ts": 1.0, "data": data});
        self.0.send_text(env.to_string()).unwrap();
    }
    fn next(&mut self) -> (String, Value) {
        loop {
            match self.0.recv(T).unwrap().expect("client sent nothing") {
                Incoming::Text(t) => {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    return (v["type"].as_str().unwrap().to_string(), v["data"].clone());
                }
                Incoming::Binary(_) => continue,
                Incoming::Closed => panic!("closed"),
            }
        }
    }
    fn expect(&mut self, kind: &str) -> Value {
        loop {
            let (k, d) = self.next();
            if k == ev::FRAME_META || k == ev::CLIENT_STATE {
                continue;
            }
            assert_eq!(k, kind, "{d}");
            return d;
        }
    }
    fn idle(&mut self) -> bool {
        self.0.recv(Duration::from_millis(20)).unwrap().is_none()
    }
}

type Events = Rc<RefCell<Vec<SessionEvent>>>;

/// A session in `mode`; `controls` is what the window in front holds (None:
/// the backend cannot list controls).
fn session(mode: Mode, private: bool, controls: Option<Vec<Control>>) -> (Client<MemTransport>, Brain, FakeHandles, Events, Value) {
    let (client_end, brain_end) = mem_pair();
    let (backends, h) = fakes::backends(private.then_some(APP));
    if let Some(c) = controls {
        *h.controls.borrow_mut() = Some(Ok(ActiveControls { window: 7, controls: c, scale: 1.0 }));
        *h.front.borrow_mut() = Some(7);
    }
    let mut cfg = ClientConfig::new("freefall-test/0.1");
    cfg.mode = mode;
    cfg.drive_consent = true;
    if private {
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: APP,
            name: "FixtureApp".into(),
        };
    }
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    let events: Events = Rc::default();
    let sink = events.clone();
    c.set_event_sink(Box::new(move |e| sink.borrow_mut().push(e)));
    c.start(Duration::from_secs(1)).unwrap();
    let create = brain.expect("session.create");
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    (c, brain, h, events, create)
}

fn cmd(id: &str, line: &str) -> Value {
    json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "drive"})
}

fn monitor(polls: Vec<Vec<UserEvent>>) -> Box<dyn FnMut() -> Vec<UserEvent>> {
    let mut polls = polls.into_iter();
    Box::new(move || polls.next().unwrap_or_default())
}

/// The person moves the mouse: three moves within a quarter second, which
/// takes over real input.
fn wiggle() -> Vec<UserEvent> {
    (0..4)
        .map(|i| UserEvent {
            kind: UserEventKind::MouseMove,
            tag: 0,
            t: 1.0 + i as f64 * 0.05,
        })
        .collect()
}

fn key() -> Vec<UserEvent> {
    vec![UserEvent {
        kind: UserEventKind::KeyDown { escape: false },
        tag: 0,
        t: 2.0,
    }]
}

fn run(brain: &mut Brain, c: &mut Client<MemTransport>, cmds: Value) -> (Option<Value>, Vec<Value>) {
    brain.say(ev::COMMANDS, json!({ "cmds": cmds }));
    c.pump(T).unwrap();
    let (k, d) = brain.next();
    let (nack, results) = if k == ev::INPUT_NACK {
        (Some(d), brain.expect(ev::COMMAND_RESULTS))
    } else {
        assert_eq!(k, ev::COMMAND_RESULTS, "{d}");
        (None, d)
    };
    (nack, results["results"].as_array().unwrap().clone())
}

#[test]
fn moving_the_mouse_does_not_stop_clicks_done_without_the_pointer() {
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    *h.hands_off.borrow_mut() = true;
    // The person moves the mouse before c2 and before c3.
    c.set_user_monitor(monitor(vec![vec![], wiggle(), wiggle()]));
    let (nack, results) = run(
        &mut brain,
        &mut c,
        json!([cmd("c1", "click 100 100"), cmd("c2", "click 200 200"), cmd("c3", "click 300 300")]),
    );
    assert_eq!(nack, None);
    for r in &results {
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["observed"]["via"], "ax-press");
    }
    assert!(*h.hands_off_asks.borrow() >= 3);
}

#[test]
fn a_key_press_still_takes_over_a_hands_off_click() {
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    *h.hands_off.borrow_mut() = true;
    c.set_user_monitor(monitor(vec![vec![], key()]));
    let (nack, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100"), cmd("c2", "click 200 200")]));
    assert_eq!(nack.unwrap()["cmd_ids"], json!(["c2"]));
    assert_eq!(results[1]["error"], "bad_command: interrupted by the user");
}

#[test]
fn a_key_pressed_during_a_step_that_ends_uncertain_is_still_a_takeover() {
    // G1: the key pressed while a slow step ran turns the step into
    // `ax_uncertain`; the batch ends there, and the key must still stop the task.
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    *h.hands_off.borrow_mut() = true;
    *h.uncertain.borrow_mut() = true;
    c.set_user_monitor(monitor(vec![vec![], key()]));
    let (nack, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100")]));
    assert!(nack.is_some(), "the key was ignored: {results:?}");
    assert!(results[0]["error"].as_str().unwrap_or_default().starts_with("ax_uncertain"), "{results:?}");
    assert_eq!(results.len(), 1, "one result per command: {results:?}");
}

#[test]
fn a_key_pressed_during_a_step_that_succeeds_is_still_a_takeover() {
    // G2-1: a one-command batch (what the brain sends) whose hands-off step
    // succeeds: the key pressed while it ran must still reach the brain.
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    *h.hands_off.borrow_mut() = true;
    c.set_user_monitor(monitor(vec![vec![], key()]));
    let (nack, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100")]));
    assert!(nack.is_some(), "the key was ignored: {results:?}");
    assert_eq!(results[0]["observed"]["via"], "ax-press", "{results:?}");
    assert_eq!(results.len(), 1, "one result per command: {results:?}");
}

#[test]
fn moving_the_mouse_during_a_hands_off_step_is_not_a_takeover_even_when_it_ended_uncertain() {
    // G2-1: the exemption belongs to the step that ran, not to the next one in the queue.
    for uncertain in [false, true] {
        let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
        *h.hands_off.borrow_mut() = true;
        *h.uncertain.borrow_mut() = uncertain;
        c.set_user_monitor(monitor(vec![vec![], wiggle()]));
        let (nack, _) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100"), cmd("c2", "click 200 200")]));
        assert!(nack.is_none(), "uncertain={uncertain}: a mouse move does not stop a step without the pointer");
    }
}

#[test]
fn moving_the_mouse_still_takes_over_real_input() {
    // A click the backend can not do without the pointer moves the real one.
    let (mut c, mut brain, _h, _, _) = session(Mode::Drive, false, None);
    c.set_user_monitor(monitor(vec![vec![], wiggle()]));
    let (nack, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100"), cmd("c2", "click 200 200")]));
    assert_eq!(nack.unwrap()["cmd_ids"], json!(["c2"]));
    assert_eq!(results[0]["observed"]["via"], "hid-events");
}

#[test]
fn moving_the_mouse_takes_over_before_real_typing_after_a_hands_off_click() {
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    *h.hands_off.borrow_mut() = true;
    c.set_user_monitor(monitor(vec![vec![], wiggle()]));
    let (nack, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100"), cmd("c2", "type \"hello\"")]));
    assert_eq!(nack.unwrap()["cmd_ids"], json!(["c2"]), "typing uses the real keyboard: takeover as before");
    assert_eq!(results[0]["observed"]["via"], "ax-press");
}

#[test]
fn a_promised_hands_off_click_never_becomes_a_real_click() {
    // Review 4: the session let the person's moves pass because the click
    // was to go through UI Automation; the control changed before the post.
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    *h.hands_off.borrow_mut() = true;
    *h.hands_off_gone.borrow_mut() = true;
    c.set_user_monitor(monitor(vec![wiggle()]));
    let (_, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100"), cmd("c2", "click 200 200")]));
    assert!(results[0]["error"].as_str().unwrap().starts_with("not_hands_off"), "{results:?}");
    assert!(h.posted.borrow().is_empty(), "the real pointer never moved");
    assert_eq!(*h.hands_off_required.borrow(), vec![true]);
    // The brain looks again: nothing after the refused line runs.
    assert_eq!(results.len(), 2);
    assert_eq!(results[1]["ok"], false);
}

#[test]
fn a_click_that_was_never_promised_hands_off_moves_the_real_pointer_as_before() {
    let (mut c, mut brain, h, events, _) = session(Mode::Drive, false, None);
    let (nack, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100")]));
    assert_eq!(nack, None);
    assert_eq!(results[0]["observed"]["via"], "hid-events");
    assert!(h.hands_off_required.borrow().is_empty());
    assert!(!events.borrow().iter().any(|e| matches!(e, SessionEvent::HandsOff { .. })));
}

#[test]
fn a_step_without_the_pointer_tells_the_app_that_a_key_stops_it() {
    // Review 5: moving the mouse no longer stops this step, so the app says what does.
    let (mut c, mut brain, h, events, _) = session(Mode::Drive, false, None);
    *h.hands_off.borrow_mut() = true;
    let (nack, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100")]));
    assert_eq!(nack, None);
    assert_eq!(results[0]["observed"]["via"], "ax-press");
    let ev = events.borrow();
    let at = |want: &dyn Fn(&SessionEvent) -> bool| ev.iter().position(want).unwrap();
    let cmd_at = at(&|e| matches!(e, SessionEvent::Command { .. }));
    let off_at = at(&|e| matches!(e, SessionEvent::HandsOff { cmd_id } if cmd_id == "c1"));
    let done_at = at(&|e| matches!(e, SessionEvent::CommandDone { .. }));
    assert!(cmd_at < off_at && off_at < done_at, "{ev:?}");
}

#[test]
fn the_input_hook_path_never_asks_ui_automation() {
    // Review 8: the backend is asked once per command, before the person's
    // input is read; however many moves arrive, they only read that answer.
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    *h.hands_off.borrow_mut() = true;
    let many: Vec<UserEvent> = (0..40)
        .map(|i| UserEvent {
            kind: UserEventKind::MouseMove,
            tag: 0,
            t: 1.0 + i as f64 * 0.01,
        })
        .collect();
    c.set_user_monitor(monitor(vec![many.clone(), many.clone(), many]));
    let (nack, _) = run(
        &mut brain,
        &mut c,
        json!([cmd("c1", "click 100 100"), cmd("c2", "click 200 200"), cmd("c3", "click 300 300")]),
    );
    assert_eq!(nack, None);
    assert_eq!(*h.hands_off_asks.borrow(), 3);
}

#[test]
fn a_hold_or_release_after_a_hands_off_click_never_acts_at_the_persons_pointer() {
    // SOL-1: the planner thinks the pointer is where `click` went; UI
    // Automation left the person's pointer where it was. A button press
    // with no point of its own would land under their cursor.
    for line in ["hold mouse", "release mouse"] {
        let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
        *h.hands_off.borrow_mut() = true;
        let (_, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100"), cmd("c2", line), cmd("c3", "click 300 300")]));
        assert_eq!(results[0]["observed"]["via"], "ax-press");
        let e = results[1]["error"].as_str().unwrap_or_default();
        assert!(e.starts_with("pointer_not_there"), "{line}: {results:?}");
        assert!(h.posted.borrow().is_empty(), "{line}: nothing reached the real pointer");
        assert!(h.held.borrow().is_empty());
        assert_eq!(*h.cursor.borrow(), None, "the fake pointer never moved");
        // The brain looks again: the rest of the batch does not run.
        assert_eq!(results[2]["ok"], false, "{results:?}");
    }
}

#[test]
fn a_hold_after_a_real_move_still_works_and_a_real_click_moves_the_pointer() {
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    *h.hands_off.borrow_mut() = true;
    let (_, results) = run(&mut brain, &mut c, json!([cmd("c1", "click 100 100"), cmd("c2", "move 50 60"), cmd("c3", "hold mouse"), cmd("c4", "release mouse")]));
    assert_eq!(results[0]["observed"]["via"], "ax-press");
    assert!(results[1]["ok"].as_bool().unwrap(), "{results:?}");
    assert!(results[2]["ok"].as_bool().unwrap(), "{results:?}");
    assert!(results[3]["ok"].as_bool().unwrap(), "{results:?}");
    assert!(h.cursor.borrow().is_some(), "a real move moved the fake pointer");
}

#[test]
fn a_background_press_does_not_compare_the_pointer_with_the_judged_point() {
    // G6: in Windows Background mode a move/click/scroll posts window messages
    // and leaves the real cursor alone; hold/release must not fail with
    // pointer_not_there just because the person's cursor is elsewhere.
    let (mut c, mut brain, h, _, _) = session(Mode::Background, true, None);
    let bg = |id: &str, line: &str| json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "background"});
    let (_, r) = run(&mut brain, &mut c, json!([bg("c1", "move 50 60")]));
    assert!(r[0]["ok"].as_bool().unwrap(), "{r:?}");
    *h.cursor.borrow_mut() = Some([400.0, 400.0]); // the person's own pointer
    let (_, r) = run(&mut brain, &mut c, json!([bg("c2", "hold mouse")]));
    assert!(r[0]["ok"].as_bool().unwrap(), "{r:?}");
    let (_, r) = run(&mut brain, &mut c, json!([bg("c3", "release mouse")]));
    assert!(r[0]["ok"].as_bool().unwrap(), "{r:?}");
}

#[test]
fn a_press_with_no_point_checks_where_the_real_pointer_is_after_any_step() {
    // SOL2-1: move, then something that does not touch the pointer (typing
    // through UI Automation, the person's own hand): the person's pointer is
    // now over Delete. `hold mouse` and `release mouse` fire there, not at the
    // point the gate judged.
    for line in ["hold mouse", "release mouse"] {
        let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
        let (_, r) = run(&mut brain, &mut c, json!([cmd("c1", "move 50 60")]));
        assert!(r[0]["ok"].as_bool().unwrap(), "{r:?}");
        let judged = h.cursor.borrow().unwrap();
        *h.cursor.borrow_mut() = Some([judged[0] + 300.0, judged[1] + 40.0]); // the person moved it
        let before = h.posted.borrow().len();
        let (_, r) = run(&mut brain, &mut c, json!([cmd("c2", line), cmd("c3", "click 10 10")]));
        let e = r[0]["error"].as_str().unwrap_or_default();
        assert!(e.starts_with("pointer_not_there"), "{line}: {r:?}");
        assert_eq!(h.posted.borrow().len(), before, "{line}: nothing was pressed");
        assert_eq!(r[1]["ok"], false, "the rest of the batch does not run");
        // Put it back where the gate judged: the same line goes through.
        *h.cursor.borrow_mut() = Some(judged);
        let (_, r) = run(&mut brain, &mut c, json!([cmd("c4", "hold mouse")]));
        assert!(r[0]["ok"].as_bool().unwrap(), "{r:?}");
    }
}

#[test]
fn a_button_held_when_the_pointer_drifts_is_let_go_with_the_refusal() {
    // G7: hold, the pointer drifts, release: the refusal must not leave the
    // button down.
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    let (_, r) = run(&mut brain, &mut c, json!([cmd("c1", "move 50 60")]));
    assert!(r[0]["ok"].as_bool().unwrap(), "{r:?}");
    let judged = h.cursor.borrow().unwrap();
    let (_, r) = run(&mut brain, &mut c, json!([cmd("c2", "hold mouse")]));
    assert!(r[0]["ok"].as_bool().unwrap(), "{r:?}");
    assert!(!h.held.borrow().is_empty(), "the button is held");
    *h.cursor.borrow_mut() = Some([judged[0] + 30.0, judged[1]]);
    let (_, r) = run(&mut brain, &mut c, json!([cmd("c3", "release mouse")]));
    assert!(r[0]["error"].as_str().unwrap_or_default().starts_with("pointer_not_there"), "{r:?}");
    assert!(h.held.borrow().is_empty(), "the held button was let go: {:?}", h.held.borrow());
}

#[test]
fn a_backend_that_cannot_read_the_pointer_is_not_refused_every_press() {
    // G7: `pointer_position` is None on a backend without it.
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, None);
    let (_, r) = run(&mut brain, &mut c, json!([cmd("c1", "move 50 60")]));
    assert!(r[0]["ok"].as_bool().unwrap(), "{r:?}");
    *h.blind.borrow_mut() = true;
    let (_, r) = run(&mut brain, &mut c, json!([cmd("c2", "hold mouse")]));
    assert!(r[0]["ok"].as_bool().unwrap(), "{r:?}");
}

fn controls() -> Vec<Control> {
    let c = |role: &str, name: &str, r: [f64; 4]| Control {
        role: role.into(),
        name: name.into(),
        rect: r,
        enabled: true,
        content: false,
    };
    vec![
        c("button", "Search", [600.0, 100.0, 80.0, 28.0]),
        c("field", "Search box", [100.0, 100.0, 480.0, 28.0]),
        c("button", "Help", [700.0, 500.0, 60.0, 28.0]),
        c("link", "Help", [700.0, 20.0, 40.0, 18.0]),
        c("button", "Send", [100.0, 400.0, 70.0, 28.0]),
    ]
}

fn ask(brain: &mut Brain, c: &mut Client<MemTransport>, q: Value) -> Value {
    brain.say(ev::AX_QUERY, q);
    c.pump(T).unwrap();
    brain.expect(ev::AX_RESULT)
}

#[test]
fn a_client_that_lists_controls_says_so_and_one_clear_match_comes_back_in_frame_pixels() {
    let (mut c, mut brain, h, _, create) = session(Mode::Drive, false, Some(controls()));
    assert!(create["capabilities"].as_array().unwrap().contains(&json!("ax.find")), "{create}");
    let r = ask(&mut brain, &mut c, json!({"query_id": "f1", "find": "the Search button"}));
    assert_eq!(
        r,
        json!({"query_id": "f1", "app": null, "elements": [],
               "found": {"role": "button", "title": "Search", "x": 600, "y": 100, "w": 80, "h": 28, "frame_seq": 1, "enabled": true}})
    );
    // Several, or none: only how many, never their names.
    let r = ask(&mut brain, &mut c, json!({"query_id": "f2", "find": "help"}));
    assert_eq!(r["count"], 2);
    assert!(r.get("found").is_none());
    let r = ask(&mut brain, &mut c, json!({"query_id": "f3", "find": "Delete"}));
    assert_eq!(r["count"], 0);
    assert_eq!(*h.control_reads.borrow(), vec![None, None, None], "full screen: the window in front");
}

#[test]
fn a_control_inside_a_document_is_marked_as_content() {
    let mut list = controls();
    list[4].content = true; // "Send" inside a mail body
    let (mut c, mut brain, _h, _, _) = session(Mode::Drive, false, Some(list));
    let r = ask(&mut brain, &mut c, json!({"query_id": "f1", "find": "Send"}));
    assert_eq!(r["found"]["content"], true);
    let r = ask(&mut brain, &mut c, json!({"query_id": "f2", "find": "Search"}));
    assert!(r["found"].get("content").is_none(), "{r}");
}

#[test]
fn without_a_controls_reader_there_is_no_capability_and_no_answer() {
    let (mut c, mut brain, _h, _, create) = session(Mode::Drive, false, None);
    assert!(!create["capabilities"].as_array().unwrap().contains(&json!("ax.find")));
    let r = ask(&mut brain, &mut c, json!({"query_id": "f1", "find": "Search"}));
    assert_eq!(r["why"], "unsupported");
}

#[test]
fn private_mode_reads_only_the_target_and_passes_its_refusal_on() {
    let (mut c, mut brain, h, _, _) = session(Mode::Background, true, Some(controls()));
    *h.controls.borrow_mut() = Some(Err("off_target_app".into()));
    let r = ask(&mut brain, &mut c, json!({"query_id": "f1", "find": "Search"}));
    assert_eq!(r["why"], "off_target_app");
    assert_eq!(*h.control_reads.borrow(), vec![Some(APP)]);
}

#[test]
fn a_control_outside_the_frame_is_not_found() {
    let mut far = controls();
    far.push(Control {
        role: "button".into(),
        name: "Elsewhere".into(),
        rect: [3000.0, 100.0, 80.0, 28.0],
        enabled: true,
        content: false,
    });
    let (mut c, mut brain, _h, _, _) = session(Mode::Drive, false, Some(far));
    let r = ask(&mut brain, &mut c, json!({"query_id": "f1", "find": "Elsewhere"}));
    assert_eq!(r["count"], 0, "on another monitor than the frame: the model looks instead");
}

#[test]
fn numbers_show_then_one_pick_rings_it_and_uses_them_up() {
    let (mut c, mut brain, h, events, _) = session(Mode::Drive, false, Some(controls()));
    let r = ask(&mut brain, &mut c, json!({"query_id": "n1", "numbers": "show"}));
    assert_eq!(r["count"], 5);
    assert_eq!(*h.control_forgets.borrow(), 0, "show may reuse a read a moment old");
    let badges = events
        .borrow()
        .iter()
        .find_map(|e| if let SessionEvent::Numbers(b) = e { Some(b.clone()) } else { None })
        .unwrap();
    assert_eq!(badges.len(), 5);
    let two = badges.iter().find(|b| b.n == 2).unwrap().control.clone();
    let r = ask(&mut brain, &mut c, json!({"query_id": "p1", "pick": 2}));
    assert_eq!(*h.control_forgets.borrow(), 1, "a pick checks the window as it is now");
    assert_eq!(r["found"]["n"], 2);
    assert_eq!(r["found"]["title"], json!(two.name));
    assert!(events.borrow().contains(&SessionEvent::NumberPicked { n: 2, rect: two.rect }));
    // Used up: another pick has nothing to pick from.
    let r = ask(&mut brain, &mut c, json!({"query_id": "p2", "pick": 3}));
    assert_eq!(r["why"], "no_numbers");
    assert!(r.get("found").is_none());
}

#[test]
fn the_first_request_typed_in_the_panel_is_about_the_window_that_was_in_front_before() {
    // SOL-8: the person opens Heffy's panel over the browser and types
    // "show numbers". The panel is in front by then; the backend must already
    // know the window before it, without anything having asked about it.
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, Some(controls()));
    *h.raw_front.borrow_mut() = Some((7, false)); // the browser
    std::thread::sleep(Duration::from_millis(150)); // the session looks every 100 ms
    c.pump(Duration::from_millis(5)).unwrap();
    *h.raw_front.borrow_mut() = Some((99, true)); // the panel
    let r = ask(&mut brain, &mut c, json!({"query_id": "n1", "numbers": "show"}));
    assert_eq!(r["count"], 5, "{r}");
    assert!(r.get("why").is_none(), "{r}");
}

#[test]
fn a_window_in_front_only_between_two_looks_is_the_one_a_panel_request_is_about() {
    // SOL2-8: the browser (7) is seen, the person switches to the editor (8)
    // and opens the panel before the next look. Only the system's foreground
    // event knows 8: the numbers and a pick are about it, never about 7.
    let (mut c, mut brain, h, events, _) = session(Mode::Drive, false, Some(controls()));
    *h.raw_front.borrow_mut() = Some((7, false));
    std::thread::sleep(Duration::from_millis(150));
    c.pump(Duration::from_millis(5)).unwrap();
    *h.front_events.borrow_mut() = vec![8]; // seen by the hook, not by a look
    *h.raw_front.borrow_mut() = Some((99, true)); // the panel
    *h.controls.borrow_mut() = Some(Ok(ActiveControls { window: 8, controls: controls(), scale: 1.0 }));
    let r = ask(&mut brain, &mut c, json!({"query_id": "n1", "numbers": "show"}));
    assert_eq!(r["count"], 5, "{r}");
    std::thread::sleep(Duration::from_millis(150));
    c.pump(Duration::from_millis(5)).unwrap();
    assert!(!events.borrow().contains(&SessionEvent::NumbersGone), "the numbers were taken for another window's");
    let r = ask(&mut brain, &mut c, json!({"query_id": "p1", "pick": 2}));
    assert_eq!(r["found"]["n"], 2, "{r}");
}

#[test]
fn without_another_window_before_it_the_panel_alone_is_still_refused() {
    let (mut c, mut brain, h, _, _) = session(Mode::Drive, false, Some(controls()));
    *h.raw_front.borrow_mut() = Some((99, true));
    c.pump(Duration::from_millis(5)).unwrap();
    let r = ask(&mut brain, &mut c, json!({"query_id": "n1", "numbers": "show"}));
    assert_eq!(r["why"], "own_window", "{r}");
}

#[test]
fn numbers_go_when_another_window_comes_to_the_front() {
    let (mut c, mut brain, h, events, _) = session(Mode::Drive, false, Some(controls()));
    ask(&mut brain, &mut c, json!({"query_id": "n1", "numbers": "show"}));
    *h.front.borrow_mut() = Some(8);
    c.pump(Duration::from_millis(5)).unwrap();
    assert_eq!(events.borrow().last(), Some(&SessionEvent::NumbersGone));
    let r = ask(&mut brain, &mut c, json!({"query_id": "p1", "pick": 1}));
    assert_eq!(r["why"], "no_numbers");
}

#[test]
fn a_pick_after_the_control_changed_is_refused() {
    let (mut c, mut brain, h, events, _) = session(Mode::Drive, false, Some(controls()));
    ask(&mut brain, &mut c, json!({"query_id": "n1", "numbers": "show"}));
    // The same window now holds other controls where the numbers were.
    let mut moved = controls();
    moved.iter_mut().for_each(|c| c.name = format!("Delete {}", c.name));
    *h.controls.borrow_mut() = Some(Ok(ActiveControls { window: 7, controls: moved, scale: 1.0 }));
    let r = ask(&mut brain, &mut c, json!({"query_id": "p1", "pick": 1}));
    assert_eq!(r["why"], "gone");
    assert_eq!(events.borrow().last(), Some(&SessionEvent::NumbersGone));
}

#[test]
fn stop_and_hide_take_the_numbers_away() {
    let (mut c, mut brain, _h, events, _) = session(Mode::Drive, false, Some(controls()));
    ask(&mut brain, &mut c, json!({"query_id": "n1", "numbers": "show"}));
    let r = ask(&mut brain, &mut c, json!({"query_id": "n2", "numbers": "hide"}));
    assert_eq!(r["count"], 0);
    assert_eq!(events.borrow().last(), Some(&SessionEvent::NumbersGone));
    ask(&mut brain, &mut c, json!({"query_id": "n3", "numbers": "show"}));
    events.borrow_mut().clear();
    c.user_stop().unwrap();
    assert!(events.borrow().contains(&SessionEvent::NumbersGone));
    while !brain.idle() {} // the stop's nack
    let r = ask(&mut brain, &mut c, json!({"query_id": "p1", "pick": 1}));
    assert_eq!(r["why"], "no_numbers");
}
