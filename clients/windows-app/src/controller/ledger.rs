//! The exactly-once ledger of task actions (issue #11).
//!
//! The same planner step must never click, type or launch twice. The brain
//! sends every action line with a `task_id` and a `step_id`; this module
//! keeps, per task, one small record per step keyed by an idempotency key
//! (SHA-256 of the action kind, the app or display it acts on, the target
//! element's id and name, the SHA-256 of any typed text, the task id and the
//! step id), and answers a repeated step instead of running it again:
//!
//! - `Applied`/`Done`: nothing runs; the client reports `already_applied`
//!   and the brain stops re-sending the step.
//! - `Uncertain` (the app was interrupted with the step running, or was
//!   restarted with it in flight): nothing runs again blindly; the client
//!   reports `uncertain` and the planner reads the screen and decides.
//! - `Failed`: it runs again only when the brain re-sends the step with an
//!   explicit `retry`; without it the client reports `not_retried`.
//!
//! The ledger lives in memory and in `ledger.json` beside the history file
//! in the app's local data folder, saved like the settings (a temp file
//! renamed over the old one). It stores no screen content and no typed
//! text, only the hex keys, the states and the brain's own ids. A command
//! without a `step_id` (an old brain) is never ledgered and runs as before;
//! dry runs never reach it. The safety gate, the kill switch and every
//! other check run before and after exactly as before: the ledger only
//! answers steps that would have been dispatched.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use heffy_client_core::lines::Line;
use heffy_client_core::protocol::WireCommand;
use heffy_client_core::session::{LedgerCall, LedgerHook, LedgerStep};

use crate::settings::{local_dir, read_json, write_json};

/// `ledger.json` beside the history file.
pub const FILE: &str = "ledger.json";
/// Steps kept per task; older finished ones are dropped first.
pub const MAX_STEPS: usize = 512;
/// Tasks kept; a task whose steps are all finished may be dropped first.
pub const MAX_TASKS: usize = 64;

/// What a step is, in the order it moves through. `Done` is reserved for a
/// planner confirmation (an `observed` the brain vouched for); today every
/// step the client ran well ends `Applied`, which answers the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Planned,
    Started,
    Applied,
    Done,
    Failed,
    Uncertain,
}

impl StepState {
    /// The step may not run again, whatever the brain asks.
    fn finished(self) -> bool {
        matches!(self, StepState::Applied | StepState::Done | StepState::Failed)
    }
}

/// The ledger's answer to a step it already knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The step is applied: never run it again.
    AlreadyApplied,
    /// The step may have run; the planner must look before anything repeats.
    Uncertain,
    /// The step failed earlier and this line carries no `retry`.
    NotRetried,
}

impl Answer {
    fn status(self) -> &'static str {
        match self {
            Answer::AlreadyApplied => "already_applied",
            Answer::Uncertain => "uncertain",
            Answer::NotRetried => "not_retried",
        }
    }
}

/// One recorded step.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Step {
    pub state: StepState,
    /// Unix seconds the state was last written.
    pub updated: u64,
}

/// The ledger, in memory and (unless built for tests) in its JSON file.
#[derive(Debug, Default)]
pub struct Ledger {
    /// `None`: memory only, nothing saved (the unit tests).
    path: Option<PathBuf>,
    /// task id -> idempotency key -> step.
    tasks: std::collections::BTreeMap<String, std::collections::BTreeMap<String, Step>>,
}

impl Ledger {
    /// The ledger of this installation: the saved file, if there is one.
    /// A step that was running when the app last quit never ran to its end
    /// as far as anyone can tell: it becomes `Uncertain`.
    pub fn load() -> Ledger {
        Ledger::load_at(local_dir().join(FILE))
    }

    /// The ledger at `path` (tests name their own folder).
    pub fn load_at(path: PathBuf) -> Ledger {
        let mut l = Ledger::in_memory();
        l.path = Some(path);
        if let Some(tasks) = read_json::<Saved>(l.path.as_ref().unwrap()) {
            for (task, steps) in tasks.tasks {
                let map: std::collections::BTreeMap<String, Step> = steps
                    .into_iter()
                    .map(|(key, mut s)| {
                        if s.state == StepState::Started {
                            s.state = StepState::Uncertain;
                        }
                        (key, s)
                    })
                    .collect();
                l.tasks.insert(task, map);
            }
        }
        l
    }

    /// A ledger that keeps nothing on disk (the unit tests).
    pub fn in_memory() -> Ledger {
        Ledger::default()
    }

    /// What the ledger says about a step about to run. `None` records it
    /// `Started` and lets it run.
    pub fn before(&mut self, key: &str, task: &str, retry: bool) -> Option<Answer> {
        let steps = self.tasks.entry(task.into()).or_default();
        let known = steps.get(key).map(|s| s.state);
        let answer = match known {
            Some(StepState::Applied | StepState::Done) => Some(Answer::AlreadyApplied),
            Some(StepState::Uncertain | StepState::Started) => Some(Answer::Uncertain),
            Some(StepState::Failed) if !retry => Some(Answer::NotRetried),
            // A planned step, an unknown one, or a failed one the brain
            // explicitly re-sends: it runs, recorded as running now.
            _ => {
                self.record(task, key, StepState::Started);
                None
            }
        };
        if answer.is_none() {
            self.save();
        }
        answer
    }

    /// The step ran (`ok`) or failed; only a step the ledger let run moves
    /// from `Started` (an answer replaced the run, so its step stays what
    /// it was).
    pub fn after(&mut self, key: &str, task: &str, ok: bool) {
        let Some(steps) = self.tasks.get_mut(task) else { return };
        let Some(step) = steps.get_mut(key) else { return };
        if step.state != StepState::Started {
            return;
        }
        step.state = if ok { StepState::Applied } else { StepState::Failed };
        step.updated = now();
        self.prune();
        self.save();
    }

    /// Records a step (or moves it on) and keeps the maps bounded.
    fn record(&mut self, task: &str, key: &str, state: StepState) {
        let steps = self.tasks.entry(task.into()).or_default();
        steps.insert(key.into(), Step { state, updated: now() });
        self.prune();
    }

    /// Keeps at most [`MAX_STEPS`] steps per task and [`MAX_TASKS`] tasks.
    /// Steps that may never run again are dropped first; a task whose steps
    /// are all finished goes when a task must go.
    fn prune(&mut self) {
        for (_, steps) in self.tasks.iter_mut() {
            while steps.len() > MAX_STEPS {
                let drop = steps
                    .iter()
                    .find(|(_, s)| s.state.finished())
                    .or_else(|| steps.iter().next())
                    .map(|(k, _)| k.clone());
                match drop {
                    Some(k) => {
                        steps.remove(&k);
                    }
                    None => break,
                }
            }
        }
        while self.tasks.len() > MAX_TASKS {
            let drop = self
                .tasks
                .iter()
                .find(|(_, s)| s.values().all(|s| s.state.finished()))
                .or_else(|| self.tasks.iter().next())
                .map(|(t, _)| t.clone());
            match drop {
                Some(t) => {
                    self.tasks.remove(&t);
                }
                None => break,
            }
        }
    }

    /// Writes the file (never in memory-only ledgers).
    fn save(&self) {
        let Some(path) = &self.path else { return };
        let saved = Saved {
            tasks: self
                .tasks
                .iter()
                .map(|(t, s)| (t.clone(), s.iter().map(|(k, v)| (k.clone(), v.clone())).collect()))
                .collect(),
        };
        let _ = write_json(path, &saved);
    }

    /// The states a task's steps are in (the controller may show it).
    pub fn task_steps(&self, task: &str) -> Vec<(String, StepState)> {
        self.tasks
            .get(task)
            .map(|s| s.iter().map(|(k, v)| (k.clone(), v.state)).collect())
            .unwrap_or_default()
    }
}

/// What `ledger.json` holds.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Saved {
    tasks: std::collections::BTreeMap<String, std::collections::BTreeMap<String, Step>>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ------------------------------------------------------------------ the key

/// The idempotency key of one step: SHA-256 over its parts, so the file
/// holds no screen content and no typed text.
pub fn key_of(step: &LedgerStep<'_>) -> String {
    let (kind, text) = match step.line {
        Line::Move { .. } => ("move", None),
        Line::Click { .. } => ("click", None),
        Line::Double { .. } => ("double", None),
        Line::Drag { .. } => ("drag", None),
        Line::Scroll { .. } => ("scroll", None),
        Line::Type { text } => ("type", Some(text.as_str())),
        Line::Press { .. } => ("press", None),
        Line::Hold { .. } => ("hold", None),
        Line::Release { .. } => ("release", None),
        Line::Wait { .. } => ("wait", None),
        Line::PressElement { .. } => ("press_element", None),
        Line::TypeElement { text, .. } => ("type_element", Some(text.as_str())),
        Line::FocusElement { .. } => ("focus_element", None),
        Line::Open { .. } => ("open", None),
        Line::NoInput { .. } => ("noop", None),
    };
    let app = match step.app {
        Some(b) => format!("pid:{}:{}", b.pid, b.start_time),
        None => format!("display:{}", step.display),
    };
    let element = match &step.element {
        Some((table, n, name)) => format!("{table}:{n}:{}", name.as_deref().unwrap_or("")),
        None => String::new(),
    };
    let text = text.map(|t| sha256_hex(t.as_bytes())).unwrap_or_default();
    let task = step.cmd.task_id.as_deref().unwrap_or("");
    let step_id = step.cmd.step_id.as_deref().unwrap_or("");
    sha256_hex(format!("\u{1}{kind}\u{1}{app}\u{1}{element}\u{1}{text}\u{1}{task}\u{1}{step_id}").as_bytes())
}

// ----------------------------------------------------------- the app's hook

/// The ledger's hook for the session: answers before a step runs, records
/// what came of it after.
pub fn hook(ledger: Arc<Mutex<Ledger>>) -> LedgerHook {
    Box::new(move |call| {
        let mut l = ledger.lock().ok()?;
        match call {
            LedgerCall::Before(step) => {
                let (task, step_id, retry) = ids(step.cmd);
                let key = key_of(step);
                match l.before(&key, &task, retry) {
                    None => None,
                    Some(a) => Some(Ok(observation(a, &task, &step_id))),
                }
            }
            LedgerCall::After(step, outcome) => {
                let (task, _, _) = ids(step.cmd);
                l.after(&key_of(step), &task, outcome.is_ok());
                None
            }
        }
    })
}

/// `(task_id, step_id, retry)` of a command; empty strings when the brain
/// sent none (the session only calls the ledger with a `step_id`).
fn ids(c: &WireCommand) -> (String, String, bool) {
    (
        c.task_id.clone().unwrap_or_default(),
        c.step_id.clone().unwrap_or_default(),
        c.retry == Some(true),
    )
}

/// The `observed` object of a ledgered result (protocol `StepObservation`).
fn observation(a: Answer, task: &str, step_id: &str) -> serde_json::Value {
    serde_json::json!({ "via": "ledger", "status": a.status(), "task_id": task, "step_id": step_id })
}

// ------------------------------------------------------------------ SHA-256

/// SHA-256, as FIPS 180-4. The tree's other SHA-256 (`update::hash_reader`)
/// uses Windows' CNG, which is Windows only; the ledger runs the same way
/// on every target the client crate builds for.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Hasher::new();
    h.update(data);
    let d = h.finish();
    d.iter().map(|b| format!("{b:02x}")).collect()
}

struct Hasher {
    state: [u32; 8],
    buf: [u8; 64],
    used: usize,
    len: u64,
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
    0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
    0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
    0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

impl Hasher {
    fn new() -> Hasher {
        Hasher {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0; 64],
            used: 0,
            len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.used > 0 {
            let take = (64 - self.used).min(data.len());
            self.buf[self.used..self.used + take].copy_from_slice(&data[..take]);
            self.used += take;
            data = &data[take..];
            if self.used == 64 {
                let block = self.buf;
                self.compress(&block);
                self.used = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.used = data.len();
        }
    }

    fn finish(mut self) -> [u8; 32] {
        let bits = self.len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.used != 56 {
            self.update(&[0]);
        }
        // update() counts what it absorbs: undo the padding's count first.
        self.len = 0;
        self.update(&bits.to_be_bytes());
        let mut out = [0u8; 32];
        for (i, w) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        let add = [a, b, c, d, e, f, g, h];
        for (s, v) in self.state.iter_mut().zip(add) {
            *s = s.wrapping_add(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use heffy_client_core::privacy::TargetBinding;

    fn command(task: &str, step: &str, retry: bool) -> WireCommand {
        serde_json::from_value(json!({
            "cmd_id": "c_1", "line": "click 10 20", "task_id": task, "step_id": step, "retry": retry,
        }))
        .unwrap()
    }

    fn step<'a>(c: &'a WireCommand, line: &'a Line) -> LedgerStep<'a> {
        LedgerStep {
            cmd: c,
            line,
            app: None,
            display: 1,
            element: None,
        }
    }

    #[test]
    fn sha256_matches_the_official_test_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // The 896-bit vector, fed in two parts like a streamed read.
        let mut h = Hasher::new();
        h.update(b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmno");
        h.update(b"ijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu");
        let d = h.finish();
        let got: String = d.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(got, "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1");
    }

    #[test]
    fn a_repeated_step_answers_already_applied_and_runs_once() {
        let c = command("7", "s1", false);
        let line = Line::Click {
            x: 10,
            y: 20,
            button: heffy_client_core::lines::Button::Left,
            count: 1,
        };
        let s = step(&c, &line);
        let key = key_of(&s);
        let mut l = Ledger::in_memory();
        assert_eq!(l.before(&key, "7", false), None); // runs
        l.after(&key, "7", true);
        assert_eq!(l.task_steps("7"), vec![(key.clone(), StepState::Applied)]);
        assert_eq!(l.before(&key, "7", false), Some(Answer::AlreadyApplied));
        assert_eq!(l.before(&key, "7", true), Some(Answer::AlreadyApplied));
    }

    #[test]
    fn a_b_a_are_three_distinct_steps_and_each_runs() {
        let mut l = Ledger::in_memory();
        for step_id in ["s1", "s2", "s3"] {
            let c = command("7", step_id, false);
            let line = Line::Click {
                x: 10,
                y: 20,
                button: heffy_client_core::lines::Button::Left,
                count: 1,
            };
            let s = step(&c, &line);
            let key = key_of(&s);
            assert_eq!(l.before(&key, "7", false), None, "{step_id}");
            l.after(&key, "7", true);
        }
        assert_eq!(l.task_steps("7").len(), 3);
    }

    #[test]
    fn a_step_left_running_becomes_uncertain_after_a_restart_and_never_repeats() {
        let c = command("7", "s1", false);
        let line = Line::Type { text: "secret".into() };
        let s = step(&c, &line);
        let key = key_of(&s);
        let dir = crate::settings::temp_dir("ledger");
        let mut l = Ledger::in_memory();
        l.path = Some(dir.join("ledger.json"));
        assert_eq!(l.before(&key, "7", false), None); // running when the app quit
        drop(l);
        let reloaded = Ledger::load_at(dir.join("ledger.json"));
        assert_eq!(reloaded.task_steps("7"), vec![(key.clone(), StepState::Uncertain)]);
        let mut reloaded = reloaded;
        assert_eq!(reloaded.before(&key, "7", false), Some(Answer::Uncertain));
        assert_eq!(reloaded.before(&key, "7", true), Some(Answer::Uncertain));
    }

    #[test]
    fn a_failed_step_reruns_only_with_the_retry_flag() {
        let c = command("7", "s1", false);
        let line = Line::Click {
            x: 10,
            y: 20,
            button: heffy_client_core::lines::Button::Left,
            count: 1,
        };
        let s = step(&c, &line);
        let key = key_of(&s);
        let mut l = Ledger::in_memory();
        assert_eq!(l.before(&key, "7", false), None);
        l.after(&key, "7", false);
        assert_eq!(l.before(&key, "7", false), Some(Answer::NotRetried));
        assert_eq!(l.before(&key, "7", true), None); // explicit retry: runs
        l.after(&key, "7", true);
        assert_eq!(l.task_steps("7"), vec![(key, StepState::Applied)]);
    }

    #[test]
    fn an_after_for_a_step_the_ledger_answered_changes_nothing() {
        let c = command("7", "s1", false);
        let line = Line::Click {
            x: 10,
            y: 20,
            button: heffy_client_core::lines::Button::Left,
            count: 1,
        };
        let s = step(&c, &line);
        let key = key_of(&s);
        let mut l = Ledger::in_memory();
        l.after(&key, "7", true); // no recorded step: nothing appears
        assert!(l.task_steps("7").is_empty());
        assert_eq!(l.before(&key, "7", false), None); // it runs like a fresh step
        l.after(&key, "7", true);
        l.after(&key, "7", false); // too late: it already ended applied
        assert_eq!(l.task_steps("7"), vec![(key, StepState::Applied)]);
    }

    #[test]
    fn the_file_holds_no_clear_text() {
        let dir = crate::settings::temp_dir("ledger");
        let mut l = Ledger::in_memory();
        l.path = Some(dir.join("ledger.json"));
        for (step_id, text) in [("s1", "Hunter2 and a whole sentence"), ("s2", "\u{4e2d}\u{6587} text")] {
            let c = command("7", step_id, false);
            let line = Line::Type { text: text.into() };
            let s = step(&c, &line);
            let key = key_of(&s);
            assert_eq!(l.before(&key, "7", false), None);
            l.after(&key, "7", true);
        }
        let bytes = std::fs::read(dir.join("ledger.json")).unwrap();
        let body = String::from_utf8_lossy(&bytes).to_lowercase();
        for secret in ["hunter2", "sentence", "\u{4e2d}\u{6587}", "click", "notepad", "button"] {
            assert!(!body.contains(secret), "the ledger file says {secret}");
        }
        let parsed: Saved = serde_json::from_slice(&bytes).unwrap();
        assert!(parsed.tasks.contains_key("7"));
    }

    #[test]
    fn different_targets_and_texts_make_different_keys() {
        let mut l = Ledger::in_memory();
        let c1 = command("7", "s1", false);
        let c2 = command("7", "s1", false);
        let click = Line::Click {
            x: 10,
            y: 20,
            button: heffy_client_core::lines::Button::Left,
            count: 1,
        };
        let type_line = Line::Type { text: "hello".into() };
        let k1 = key_of(&step(&c1, &click));
        let k2 = key_of(&step(&c1, &type_line));
        assert_ne!(k1, k2);
        // The same action for another task or step never shares the key.
        let c3 = command("8", "s1", false);
        let c4 = command("7", "s2", false);
        assert_ne!(k1, key_of(&step(&c3, &click)));
        assert_ne!(k1, key_of(&step(&c4, &click)));
        // The typed text is hashed, never compared in clear.
        assert_eq!(k2, key_of(&step(&c2, &type_line)));
        let other = Line::Type { text: "HELLO".into() };
        assert_ne!(k2, key_of(&step(&c1, &other)));
        // Each runs once.
        for k in [k1.clone(), k2.clone()] {
            assert_eq!(l.before(&k, "7", false), None);
            l.after(&k, "7", true);
            assert_eq!(l.before(&k, "7", false), Some(Answer::AlreadyApplied));
        }
        // The bound app instance is part of the key.
        let mut bound = step(&c1, &click);
        bound.app = Some(TargetBinding { pid: 42, start_time: 7 });
        assert_ne!(k1, key_of(&bound));
        // So is the element a line acts on.
        let mut el = step(&c1, &click);
        el.element = Some(("t1".into(), 3, Some("Save".into())));
        let el_key = key_of(&el);
        assert_ne!(k1, el_key);
        assert_eq!(el_key, key_of(&el));
        let mut renamed = step(&c1, &click);
        renamed.element = Some(("t1".into(), 3, Some("Send".into())));
        assert_ne!(el_key, key_of(&renamed));
    }

    #[test]
    fn the_maps_stay_bounded() {
        let mut l = Ledger::in_memory();
        let click = Line::Click {
            x: 10,
            y: 20,
            button: heffy_client_core::lines::Button::Left,
            count: 1,
        };
        for t in 0..(MAX_TASKS + 8) {
            let task = format!("{t}");
            for s in 0..12 {
                let c = command(&task, &format!("s{s}"), false);
                let key = key_of(&step(&c, &click));
                assert_eq!(l.before(&key, &task, false), None);
                l.after(&key, &task, true);
            }
        }
        assert!(l.tasks.len() <= MAX_TASKS, "{} tasks", l.tasks.len());
        let first = l.tasks.first_key_value().unwrap();
        assert!(first.1.len() <= MAX_STEPS);
    }
}
