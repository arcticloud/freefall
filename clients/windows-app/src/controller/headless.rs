//! `heffy --headless-test --script FILE [--out FILE] [--brain URL]
//! [--no-brain] [--fake] [--timeout SECS]`: the controller with the real
//! brain host and sessions, but no windows. The microphone is a scripted one
//! fed from WAV files or tones; speech is silent. Every AppView change,
//! overlay command, UI effect and session event is one JSON line on stdout
//! and in `--out` (default `%TEMP%\freefall-headless.jsonl`). Exits 0 when
//! every step passed.
//!
//! The script is a JSON array of steps:
//!
//! ```json
//! [
//!   {"save_key_from_env": "OPENROUTER_API_KEY"},
//!   {"settings": {"brain_url": "ws://127.0.0.1:8795/v1/session", "stt": "fake:search"}},
//!   {"action": {"type": "accept_disclosure"}},
//!   {"wait": {"connected": true, "timeout": 90}},
//!   {"action": {"type": "ask", "text": "scroll down"}},
//!   {"wait": {"event": "task:done", "timeout": 60}},
//!   {"action": {"type": "talk_down"}},
//!   {"feed": {"tone": 1.0}},
//!   {"action": {"type": "talk_up"}},
//!   {"wait": {"event": "task:", "contains": "search", "timeout": 60}},
//!   {"wait": {"history": "done"}},
//!   {"sleep": 1.0},
//!   {"action": {"type": "delete_key", "env": "OPENROUTER_API_KEY"}}
//! ]
//! ```
//!
//! `feed` also takes `{"wav": "path"}` or `{"silence": seconds}`. A key value
//! read by `save_key_from_env` is never printed. `{"sound": "playing"}` (or
//! "silent", "unknown") sets what the output meter reports from then on
//! (S17): the scripted microphone hears no speakers, so it starts "silent".

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::applog::{self, log};
use super::ports::*;
use super::state::{Conn, Controller, Effect};
use super::{Silent, parse_options, platform, real_ports, session};
use crate::contracts::{CHUNK_BYTES, MicSource, Settings, UiAction};

type ChunkFn = Box<dyn FnMut(Vec<u8>) + Send>;
type LevelFn = Box<dyn FnMut(f32) + Send>;

/// The output meter as the script sets it: a steady peak, or no readings.
#[derive(Clone)]
pub struct ScriptSound(Arc<Mutex<Option<f32>>>);

impl Default for ScriptSound {
    fn default() -> Self {
        ScriptSound(Arc::new(Mutex::new(Some(0.0))))
    }
}

impl super::wakesound::SoundMeter for ScriptSound {
    fn start(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn stop(&mut self) {}
    fn readings(&self, since: Instant) -> Option<Vec<(Instant, f32)>> {
        let peak = (*lock(&self.0))?;
        let now = Instant::now();
        let mut t = since;
        let mut out = Vec::new();
        while t <= now {
            out.push((t, peak));
            t += Duration::from_millis(25);
        }
        out.push((now, peak));
        Some(out)
    }
}

/// A microphone whose audio the script provides.
#[derive(Clone, Default)]
pub struct ScriptMic {
    open: Arc<Mutex<Option<(ChunkFn, LevelFn)>>>,
}

impl MicSource for ScriptMic {
    fn start(&mut self, _device: Option<&str>, on_chunk: ChunkFn, on_level: LevelFn) -> Result<(), String> {
        *lock(&self.open) = Some((on_chunk, on_level));
        Ok(())
    }
    fn stop(&mut self) -> Result<(), String> {
        *lock(&self.open) = None;
        Ok(())
    }
}

impl ScriptMic {
    /// Delivers one 40 ms chunk; false when the mic is not open.
    pub fn feed_chunk(&self, chunk: &[u8]) -> bool {
        let mut g = lock(&self.open);
        let Some((on_chunk, on_level)) = g.as_mut() else {
            return false;
        };
        let samples: Vec<i16> = chunk
            .chunks_exact(2)
            .map(|p| i16::from_le_bytes([p[0], p[1]]))
            .collect();
        on_level(crate::audio::level::level(&samples));
        on_chunk(chunk.to_vec());
        true
    }
}

fn pcm_bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn wav_pcm(path: &str) -> Result<Vec<u8>, String> {
    use crate::audio::convert::{Converter, parse_wav};
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let (fmt, data) = parse_wav(&bytes)?;
    let mut c = Converter::new(fmt, crate::contracts::AUDIO_RATE)?;
    let mut out = Vec::new();
    c.push(data, &mut out);
    c.finish(&mut out);
    Ok(pcm_bytes(&out))
}

struct Out {
    file: Option<File>,
    start: Instant,
}

impl Out {
    fn line(&mut self, mut v: Value) {
        if let Value::Object(o) = &mut v {
            o.insert(
                "t".into(),
                json!((self.start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0),
            );
        }
        let s = v.to_string();
        println!("{s}");
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{s}");
        }
    }
}

struct Runner {
    ctl: Controller,
    wake_rx: std::sync::mpsc::Receiver<()>,
    out: Out,
    seen: Vec<String>,
    mic: ScriptMic,
    sound: ScriptSound,
    actions: std::sync::mpsc::Sender<UiAction>,
}

impl Runner {
    fn pump_once(&mut self, wait: Duration) {
        let _ = self.wake_rx.recv_timeout(wait);
        while self.wake_rx.try_recv().is_ok() {}
        self.ctl.tick();
        for e in self.ctl.take_effects() {
            let v = match e {
                Effect::Render(view) => json!({"kind": "view", "view": view}),
                Effect::Overlay(cmd) => json!({"kind": "overlay", "cmd": cmd}),
                Effect::SetShortcuts { talk, open } => {
                    json!({"kind": "ui", "effect": "set_shortcuts", "talk": talk, "open": open})
                }
                Effect::Notify { title, body } => {
                    json!({"kind": "ui", "effect": "notify", "title": title, "body": body})
                }
                other => json!({"kind": "ui", "effect": format!("{other:?}").to_lowercase()}),
            };
            self.out.line(v);
        }
        for ev in self.ctl.take_trace() {
            self.out.line(json!({"kind": "event", "event": ev}));
            self.seen.push(ev);
        }
    }

    fn pump(&mut self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end {
            self.pump_once(Duration::from_millis(50).min(end.saturating_duration_since(Instant::now())));
        }
    }

    fn step(&mut self, step: &Value) -> Result<(), String> {
        let obj = step.as_object().ok_or("a step must be an object")?;
        if let Some(a) = obj.get("action") {
            let action: UiAction = serde_json::from_value(a.clone()).map_err(|e| format!("bad action: {e}"))?;
            let _ = self.actions.send(action);
            self.pump_once(Duration::ZERO);
        } else if let Some(partial) = obj.get("settings") {
            let mut base = serde_json::to_value(self.ctl.settings()).map_err(|e| e.to_string())?;
            if let (Value::Object(b), Value::Object(p)) = (&mut base, partial) {
                for (k, v) in p {
                    b.insert(k.clone(), v.clone());
                }
            }
            let settings: Settings = serde_json::from_value(base).map_err(|e| format!("bad settings: {e}"))?;
            let _ = self.actions.send(UiAction::SaveSettings { settings });
            self.pump_once(Duration::ZERO);
        } else if let Some(name) = obj.get("save_key_from_env").and_then(Value::as_str) {
            if !keys_from_env_allowed(cfg!(debug_assertions)) {
                return Err("save_key_from_env works in a debug build only".into());
            }
            let value = std::env::var(name).map_err(|_| format!("{name} is not set in the environment"))?;
            let _ = self.actions.send(UiAction::SaveKey {
                env: name.into(),
                value: value.into(),
            });
            self.pump_once(Duration::ZERO);
        } else if let Some(f) = obj.get("feed") {
            let pcm = if let Some(p) = f.get("wav").and_then(Value::as_str) {
                wav_pcm(p)?
            } else if let Some(s) = f.get("tone").and_then(Value::as_f64) {
                pcm_bytes(&crate::audio::pcm::tone(220.0, s, 0.3))
            } else if let Some(s) = f.get("silence").and_then(Value::as_f64) {
                vec![0u8; (s * f64::from(crate::contracts::AUDIO_RATE)) as usize * 2]
            } else {
                return Err("feed needs wav, tone or silence".into());
            };
            let n = pcm.len().div_ceil(CHUNK_BYTES);
            for chunk in pcm.chunks(CHUNK_BYTES) {
                if !self.mic.feed_chunk(chunk) {
                    return Err("feed: the microphone is not open (talk_down or live first)".into());
                }
                self.pump(Duration::from_millis(40)); // real time, as a mic would
            }
            self.out.line(json!({"kind": "fed", "chunks": n, "bytes": pcm.len()}));
        } else if let Some(s) = obj.get("sound").and_then(Value::as_str) {
            *lock(&self.sound.0) = match s {
                "silent" => Some(0.0),
                "playing" => Some(0.5),
                "unknown" => None,
                _ => return Err("sound is silent, playing or unknown".into()),
            };
        } else if let Some(s) = obj.get("sleep").and_then(Value::as_f64) {
            self.pump(Duration::from_secs_f64(s));
        } else if let Some(w) = obj.get("wait") {
            let timeout = Duration::from_secs_f64(w.get("timeout").and_then(Value::as_f64).unwrap_or(60.0));
            let from = self.seen.len();
            let end = Instant::now() + timeout;
            loop {
                if self.met(w, from)? {
                    break;
                }
                if Instant::now() >= end {
                    return Err(format!("timed out after {} s waiting for {w}", timeout.as_secs()));
                }
                self.pump_once(Duration::from_millis(100));
            }
        } else {
            return Err(format!("unknown step {step}"));
        }
        Ok(())
    }

    fn met(&mut self, w: &Value, from: usize) -> Result<bool, String> {
        if let Some(c) = w.get("connected").and_then(Value::as_bool) {
            return Ok((*self.ctl.conn() == Conn::Connected) == c);
        }
        if let Some(prefix) = w.get("event").and_then(Value::as_str) {
            let contains = w.get("contains").and_then(Value::as_str).unwrap_or("");
            let since = if w.get("any_time").and_then(Value::as_bool) == Some(true) {
                0
            } else {
                from
            };
            return Ok(self.seen[since..]
                .iter()
                .any(|e| e.starts_with(prefix) && e.to_lowercase().contains(&contains.to_lowercase())));
        }
        if let Some(status) = w.get("history").and_then(Value::as_str) {
            self.ctl.flush_history();
            let h = crate::history::History::load_from(&crate::settings::local_dir());
            return Ok(h.items().iter().any(|i| i.status == status));
        }
        if let Some(state) = w.get("brain").and_then(Value::as_str) {
            let v = serde_json::to_value(&self.ctl.view().brain.state).unwrap_or_default();
            return Ok(v.as_str() == Some(state));
        }
        Err(format!("unknown wait {w}"))
    }
}

/// A release build runs a script only with `--fake` (no real screen, input
/// or capture); a debug build may drive the real back ends (S4i).
pub fn allowed(fake: bool, debug: bool) -> Result<(), String> {
    if fake || debug {
        Ok(())
    } else {
        Err("--headless-test needs --fake in a release build".into())
    }
}

/// `save_key_from_env` writes into Credential Manager: debug builds only.
pub fn keys_from_env_allowed(debug: bool) -> bool {
    debug
}

pub fn run(args: &[String]) -> Result<(), String> {
    platform::attach_console();
    platform::dpi_aware();
    let (mut opts, extra) = parse_options(args)?;
    allowed(opts.fake, cfg!(debug_assertions))?;
    opts.trace = true;
    let get = |k: &str| extra.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone());
    let script_path = get("--script").ok_or("--headless-test needs --script FILE")?;
    let out_path = get("--out")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("freefall-headless.jsonl"));
    let overall = Duration::from_secs(get("--timeout").and_then(|t| t.parse().ok()).unwrap_or(600));
    let steps: Vec<Value> =
        serde_json::from_slice(&std::fs::read(&script_path).map_err(|e| format!("{script_path}: {e}"))?)
            .map_err(|e| format!("{script_path}: {e}"))?;
    applog::init(&applog::default_path());
    log("headless test starts");

    let (atx, arx) = channel();
    let (wake_tx, wake_rx) = channel::<()>();
    let wake_tx = Mutex::new(wake_tx);
    let wake: Wake = Arc::new(move || {
        let _ = lock(&wake_tx).send(());
    });
    let (itx, irx) = channel();
    let mic = ScriptMic::default();
    let sound = ScriptSound::default();
    let voice: session::SharedVoice = Arc::new(Mutex::new(None));
    let ports = real_ports(
        &opts,
        itx.clone(),
        wake.clone(),
        Box::new(mic.clone()),
        Box::new(Silent),
        voice,
        Box::new(sound.clone()),
        Box::new(super::ports::NeverAway),
    )?;
    let ctl = Controller::new(opts.clone(), ports, arx, wake, (itx, irx));
    let mut r = Runner {
        ctl,
        wake_rx,
        out: Out {
            file: File::create(&out_path).ok(),
            start: Instant::now(),
        },
        seen: Vec::new(),
        mic,
        sound,
        actions: atx,
    };
    r.out.line(json!({"kind": "start", "script": script_path, "fake": opts.fake, "no_brain": opts.no_brain, "brain": opts.brain_url, "data_dir": crate::settings::data_dir(), "local_dir": crate::settings::local_dir()}));
    r.ctl.start();
    r.pump_once(Duration::ZERO);
    let started = Instant::now();
    let mut result = Ok(());
    for (i, step) in steps.iter().enumerate() {
        r.out.line(json!({"kind": "step", "n": i + 1, "step": step}));
        if started.elapsed() > overall {
            result = Err(format!("the script ran over {} s", overall.as_secs()));
            break;
        }
        if let Err(e) = r.step(step) {
            result = Err(format!("step {}: {e}", i + 1));
            break;
        }
    }
    r.ctl.shutdown();
    r.pump(Duration::from_millis(300));
    std::thread::sleep(Duration::from_secs(1)); // the worker stops the brain
    match &result {
        Ok(()) => r.out.line(json!({"kind": "done", "ok": true})),
        Err(e) => r.out.line(json!({"kind": "done", "ok": false, "error": e})),
    }
    log(&format!(
        "headless test ends: {}",
        if result.is_ok() { "ok" } else { "failed" }
    ));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S4i: a release build runs scripts only against the fake screen and
    /// input, and never writes a key into Credential Manager.
    #[test]
    fn a_release_build_runs_scripts_on_fakes_only() {
        assert!(allowed(true, false).is_ok(), "check-msi.ps1 runs --headless-test --fake on the installed app");
        assert!(allowed(false, true).is_ok(), "a debug build may drive the real back ends");
        let e = allowed(false, false).unwrap_err();
        assert!(e.contains("--fake"), "{e}");
        assert!(keys_from_env_allowed(true));
        assert!(!keys_from_env_allowed(false));
    }
}
