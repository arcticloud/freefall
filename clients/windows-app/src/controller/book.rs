//! Task bookkeeping for History (port of macOS `TaskBook`, `Step.words`)
//! and the planner memory (port of `MemoryStore`).

use std::path::{Path, PathBuf};
use std::time::Instant;

use freefall_client_core::protocol::ClockReport;
use serde::{Deserialize, Serialize};

use crate::contracts::HistoryItem;

/// One task of this brain session as History shows it.
#[derive(Clone, Debug)]
pub struct TaskRec {
    /// "<brain session>/<task id>": task ids restart with every session.
    pub id: String,
    pub title: String,
    pub status: String,
    pub mode: String,
    pub started_at: f64,
    pub started: Instant,
    pub seconds: Option<f64>,
    pub steps: Vec<StepRec>,
    pub answer: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StepRec {
    pub cmd_id: String,
    pub words: String,
    pub ok: Option<bool>,
    /// "see 120 ms, think 800 ms, ..." once the clock report came.
    pub timing: Option<String>,
}

impl StepRec {
    pub fn text(&self) -> String {
        let mut s = self.words.clone();
        if self.ok == Some(false) {
            s.push_str(" (failed)");
        }
        if let Some(t) = &self.timing {
            s.push_str(" - ");
            s.push_str(t);
        }
        s
    }
}

impl TaskRec {
    pub fn finished(&self) -> bool {
        self.status == "done" || self.status == "stopped"
    }

    pub fn item(&self) -> HistoryItem {
        HistoryItem {
            id: self.id.clone(),
            title: self.title.clone(),
            status: self.status.clone(),
            mode: self.mode.clone(),
            started_at: self.started_at,
            seconds: self.seconds.unwrap_or_else(|| self.started.elapsed().as_secs_f64()),
            steps: self.steps.iter().map(StepRec::text).collect(),
            answer: self.answer.clone(),
        }
    }

    pub fn last_step(&self) -> Option<String> {
        self.steps.last().map(|s| s.words.clone())
    }
}

/// The step timings of a `clock.report`, as macOS names them in History.
pub fn timing(c: &ClockReport) -> Option<String> {
    let parts: Vec<String> = [
        ("see", c.obs),
        ("send", c.net),
        ("think", c.inf),
        ("act", c.disp),
        ("app", c.app),
        ("check", c.fb),
    ]
    .iter()
    .filter_map(|(name, v)| {
        v.filter(|v| v.is_finite())
            .map(|v| format!("{name} {} ms", v.round() as i64))
    })
    .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// Plain words for a command line ("click 712 116" -> "Clicked").
pub fn words(line: &str) -> String {
    let line = line.trim();
    let (verb, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let quoted = || {
        let r = rest.trim_matches('"');
        format!("\"{r}\"")
    };
    match verb {
        "type" => format!("Typed {}", quoted()),
        "click" | "right" | "rightclick" => "Clicked".into(),
        "double" | "doubleclick" => "Double-clicked".into(),
        "press" | "key" | "hotkey" => format!("Pressed {}", rest.split_whitespace().collect::<Vec<_>>().join("+")),
        "scroll" => "Scrolled".into(),
        "drag" => "Dragged".into(),
        "move" | "hover" => "Moved".into(),
        "wait" => format!("Waited {rest} ms"),
        "say" => format!("Said {}", quoted()),
        "done" | "finish" => {
            if rest.is_empty() {
                "Done".into()
            } else {
                rest.trim_matches('"').to_string()
            }
        }
        "inspect" => "Looked closer".into(),
        "open" => format!("Opened {}", rest.trim_matches('"')),
        "point" => "Pointed".into(),
        "draw" => "Drew".into(),
        _ if verb.starts_with('#') => "Pressed".into(),
        _ => line.to_string(),
    }
}

/// `type ...` lines are what an Insert answer runs as.
pub fn is_type_line(line: &str) -> bool {
    line.trim_start().starts_with("type ")
}

// ------------------------------------------------------------------ memory

pub const MAX_TASKS: usize = 12;
pub const MAX_PREFERENCES: usize = 12;
pub const MAX_ENTRY_CHARS: usize = 200;
pub const MAX_CONTEXT_CHARS: usize = 1500;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub tasks: Vec<String>,
    pub preferences: Vec<String>,
    #[serde(skip)]
    path: PathBuf,
}

impl Memory {
    pub fn load(dir: &Path) -> Memory {
        let path = dir.join("memory.json");
        let mut m: Memory = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        m.path = path;
        m
    }

    pub fn record(&mut self, task: &str) {
        let Some(t) = clean(task) else { return };
        self.tasks.retain(|x| !x.eq_ignore_ascii_case(&t));
        self.tasks.insert(0, t);
        self.tasks.truncate(MAX_TASKS);
        if let Some(p) = stated_preference(task).and_then(|p| clean(&p)) {
            self.preferences.retain(|x| !x.eq_ignore_ascii_case(&p));
            self.preferences.insert(0, p);
            self.preferences.truncate(MAX_PREFERENCES);
        }
        let _ = self.save();
    }

    pub fn save(&self) -> Result<(), String> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        crate::settings::write_json(&self.path, self)
    }

    /// The planner context (`memory.set`).
    pub fn context(&self) -> String {
        let mut lines = Vec::new();
        if !self.preferences.is_empty() {
            lines.push(format!("Stated preferences: {}", self.preferences.join(" | ")));
        }
        if !self.tasks.is_empty() {
            lines.push(format!("Recent tasks (newest first): {}", self.tasks.join(" | ")));
        }
        lines.join("\n").chars().take(MAX_CONTEXT_CHARS).collect()
    }
}

/// One line, capped, with anything that looks like a key or password dropped.
pub fn clean(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    if ["password", "passcode", "api key", "secret", "token"]
        .iter()
        .any(|w| lower.contains(w))
    {
        return None;
    }
    let t = text
        .split_whitespace()
        .filter(|w| !looks_secret(w))
        .collect::<Vec<_>>()
        .join(" ");
    (!t.is_empty()).then(|| t.chars().take(MAX_ENTRY_CHARS).collect())
}

fn looks_secret(w: &str) -> bool {
    let core = w.trim_matches(|c: char| c.is_ascii_punctuation());
    core.chars().count() >= 20
        && core.chars().all(|c| c.is_alphanumeric() || "-_./+=".contains(c))
        && core.chars().any(|c| c.is_numeric())
        && core.chars().any(|c| c.is_alphabetic())
}

/// "Remember that I use Arc", "I prefer dark mode", "always reply in French".
pub fn stated_preference(text: &str) -> Option<String> {
    let t = text.trim();
    let lower = t.to_lowercase();
    for p in ["remember that ", "remember: ", "remember "] {
        if lower.starts_with(p) {
            return Some(t[p.len()..].to_string());
        }
    }
    for p in [
        "i prefer ",
        "i always ",
        "i never ",
        "i like ",
        "i use ",
        "call me ",
        "always ",
        "never ",
        "my name is ",
    ] {
        if lower.starts_with(p) {
            return Some(t.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_say_what_a_line_did() {
        assert_eq!(words("click 712 116"), "Clicked");
        assert_eq!(words("type \"hello\""), "Typed \"hello\"");
        assert_eq!(words("press ctrl s"), "Pressed ctrl+s");
        assert_eq!(words("scroll down 3"), "Scrolled");
        assert_eq!(words("done"), "Done");
        assert_eq!(words("weird thing"), "weird thing");
    }

    #[test]
    fn memory_keeps_tasks_and_drops_secrets() {
        let mut m = Memory::default();
        m.record("open the mail");
        m.record("I prefer dark mode");
        m.record("my password is hunter2");
        m.record("use sk-abc123def456ghi789jkl0 for it");
        m.record("Open the mail");
        assert_eq!(m.tasks, ["Open the mail", "use for it", "I prefer dark mode"]);
        assert_eq!(m.preferences, ["I prefer dark mode"]);
        let c = m.context();
        assert!(
            c.starts_with("Stated preferences: I prefer dark mode\nRecent tasks"),
            "{c}"
        );
    }

    #[test]
    fn timings_are_rounded_and_named() {
        let c = ClockReport {
            cmd_id: "c1".into(),
            obs: Some(120.4),
            net: None,
            inf: Some(799.6),
            line: None,
            disp: Some(5.0),
            app: None,
            fb: None,
        };
        assert_eq!(timing(&c).unwrap(), "see 120 ms, think 800 ms, act 5 ms");
    }
}
