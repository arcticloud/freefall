//! Task history at `%APPDATA%\Freefall\history.json`. Work package C.
//!
//! A JSON array of [`HistoryItem`]s, newest first, at most [`CAP`]. Saved
//! atomically like the settings; an item with fields missing gets their
//! defaults, an item that cannot be read is skipped, and a file that is not
//! a JSON array is kept as `history.json.bad`.
//!
//! The controller marks it changed ([`History::mark`]) on every task and
//! step; a writer thread saves it at most every [`SAVE_EVERY`]
//! ([`History::save_due`]) and once more at exit ([`History::flush`]), so a
//! task of thousands of commands never writes on the UI thread per command.
#![allow(dead_code)]

use crate::contracts::HistoryItem;
use crate::settings::{data_dir, read_json, set_aside, write_json};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const FILE: &str = "history.json";
/// Items kept.
pub const CAP: usize = 200;
/// Steps kept per item (the newest), and the longest title and answer.
pub const MAX_STEPS: usize = 300;
pub const MAX_TITLE_CHARS: usize = 300;
pub const MAX_ANSWER_CHARS: usize = 4000;
pub const MAX_STEP_CHARS: usize = 300;
/// At most one save this often while a task runs.
pub const SAVE_EVERY: Duration = Duration::from_secs(2);

/// The writer thread: saves the newest snapshot it was sent.
struct Writer {
    tx: Sender<Vec<HistoryItem>>,
    join: JoinHandle<()>,
}

pub struct History {
    items: Vec<HistoryItem>,
    path: PathBuf,
    dirty: bool,
    last_save: Option<Instant>,
    writer: Option<Writer>,
}

impl Default for History {
    fn default() -> Self {
        History::empty(data_dir().join(FILE))
    }
}

fn cut(s: &mut String, max: usize) {
    if s.chars().count() > max {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('\u{2026}');
        *s = t;
    }
}

/// An item within the limits: the model names tasks and writes answers.
pub fn clamp_item(i: &mut HistoryItem) {
    cut(&mut i.title, MAX_TITLE_CHARS);
    if let Some(a) = i.answer.as_mut() {
        cut(a, MAX_ANSWER_CHARS);
    }
    if i.steps.len() > MAX_STEPS {
        let extra = i.steps.len() - MAX_STEPS;
        i.steps.drain(..extra);
    }
    for s in &mut i.steps {
        cut(s, MAX_STEP_CHARS);
    }
}

impl History {
    pub fn load() -> Self {
        Self::load_from(&data_dir())
    }

    /// The history in `dir` (tests use a temp folder).
    pub fn load_from(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let mut items: Vec<HistoryItem> = match read_json::<Value>(&path) {
            Some(Value::Array(values)) => values.into_iter().filter_map(item).collect(),
            Some(_) => {
                set_aside(&path);
                Vec::new()
            }
            None => Vec::new(),
        };
        sort(&mut items);
        items.truncate(CAP);
        items.iter_mut().for_each(clamp_item);
        History { items, ..History::empty(path) }
    }

    fn empty(path: PathBuf) -> Self {
        History {
            items: Vec::new(),
            path,
            dirty: false,
            last_save: None,
            writer: None,
        }
    }

    /// Adds or replaces (same id) an item, newest first, keeps the last 200.
    pub fn upsert(&mut self, mut item: HistoryItem) {
        clamp_item(&mut item);
        match self.items.iter_mut().find(|i| i.id == item.id) {
            Some(old) => *old = item,
            None => self.items.push(item),
        }
        sort(&mut self.items);
        self.items.truncate(CAP);
    }

    pub fn get(&self, id: &str) -> Option<&HistoryItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn remove(&mut self, id: &str) {
        self.items.retain(|i| i.id != id);
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn items(&self) -> &[HistoryItem] {
        &self.items
    }

    /// The newest `n`, for the panel's recent list.
    pub fn recent(&self, n: usize) -> Vec<HistoryItem> {
        self.items.iter().take(n).cloned().collect()
    }

    /// Writes now, on this thread.
    pub fn save(&self) -> Result<(), String> {
        write_json(&self.path, &self.items)
    }

    /// Changed: saved by the next [`History::save_due`] or [`History::flush`].
    pub fn mark(&mut self) {
        self.dirty = true;
    }

    /// Sends a snapshot to the writer thread when changed and the last save
    /// is [`SAVE_EVERY`] ago. Call often (every UI tick).
    pub fn save_due(&mut self) {
        if !self.dirty || self.last_save.is_some_and(|t| t.elapsed() < SAVE_EVERY) {
            return;
        }
        self.dirty = false;
        self.last_save = Some(Instant::now());
        let snapshot = self.items.clone();
        if self.writer.is_none() {
            let (tx, rx) = channel::<Vec<HistoryItem>>();
            let path = self.path.clone();
            let join = std::thread::Builder::new().name("freefall-history".into()).spawn(move || {
                while let Ok(mut items) = rx.recv() {
                    // Only the newest snapshot matters.
                    while let Ok(newer) = rx.try_recv() {
                        items = newer;
                    }
                    if let Err(e) = write_json(&path, &items) {
                        eprintln!("freefall-app: history: {e}");
                    }
                }
            });
            match join {
                Ok(join) => self.writer = Some(Writer { tx, join }),
                Err(_) => {
                    let _ = self.save();
                    return;
                }
            }
        }
        if let Some(w) = &self.writer {
            let _ = w.tx.send(snapshot);
        }
    }

    /// Everything on disk before this returns (exit, tests): the writer
    /// finishes, then what is still unsaved is written here.
    pub fn flush(&mut self) -> Result<(), String> {
        if let Some(w) = self.writer.take() {
            drop(w.tx);
            let _ = w.join.join();
        }
        if std::mem::take(&mut self.dirty) {
            self.last_save = Some(Instant::now());
            return self.save();
        }
        Ok(())
    }
}

/// Newest first; equal start times keep their order.
fn sort(items: &mut [HistoryItem]) {
    items.sort_by(|a, b| b.started_at.total_cmp(&a.started_at));
}

/// One stored item, missing fields filled from the defaults.
fn item(v: Value) -> Option<HistoryItem> {
    let Value::Object(fields) = v else { return None };
    let mut base = serde_json::to_value(HistoryItem::default()).ok()?;
    let obj = base.as_object_mut()?;
    for (k, v) in fields {
        if obj.contains_key(&k) && !v.is_null() {
            obj.insert(k, v);
        }
    }
    serde_json::from_value(base)
        .ok()
        .filter(|i: &HistoryItem| !i.id.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::temp_dir;

    fn task(id: &str, started_at: f64) -> HistoryItem {
        HistoryItem {
            id: id.into(),
            title: format!("task {id}"),
            started_at,
            ..Default::default()
        }
    }

    #[test]
    fn newest_first_replace_by_id_and_cap() {
        let dir = temp_dir("history");
        let mut h = History::load_from(&dir);
        assert!(h.items().is_empty());
        h.upsert(task("a", 1.0));
        h.upsert(task("b", 3.0));
        h.upsert(task("c", 2.0));
        let ids: Vec<_> = h.items().iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["b", "c", "a"]);
        let mut done = task("c", 2.0);
        done.status = "done".into();
        done.answer = Some("It is 4 pm.".into());
        h.upsert(done.clone());
        assert_eq!(h.items().len(), 3);
        assert_eq!(h.get("c"), Some(&done));

        h.save().unwrap();
        let again = History::load_from(&dir);
        assert_eq!(again.items(), h.items());

        for n in 0..250 {
            h.upsert(task(&format!("t{n}"), 10.0 + n as f64));
        }
        assert_eq!(h.items().len(), CAP);
        assert_eq!(h.items()[0].id, "t249");
        assert!(h.get("a").is_none(), "the oldest went first");
        h.save().unwrap();
        assert_eq!(History::load_from(&dir).items().len(), CAP);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// M4: 2000 commands in one task are not 2000 writes, and the model's
    /// long titles, answers and step lists are cut.
    #[test]
    fn saves_are_debounced_and_items_bounded() {
        let dir = temp_dir("history-debounce");
        let mut h = History::load_from(&dir);
        let t0 = Instant::now();
        let mut item = task("s/1", 1.0);
        item.title = "x".repeat(10_000);
        item.answer = Some("y".repeat(100_000));
        for i in 0..2000 {
            item.steps.push(format!("Clicked #{i}"));
            h.upsert(item.clone());
            h.mark();
            h.save_due();
        }
        let ui = t0.elapsed();
        println!("2000 commands: {ui:?} on the UI thread");
        assert!(ui < Duration::from_millis(1500), "{ui:?}");
        h.flush().unwrap();
        let back = History::load_from(&dir);
        let i = &back.items()[0];
        assert_eq!(i.steps.len(), MAX_STEPS);
        assert_eq!(i.steps.last().map(String::as_str), Some("Clicked #1999"), "the newest steps are kept");
        assert_eq!(i.title.chars().count(), MAX_TITLE_CHARS);
        assert_eq!(i.answer.as_ref().unwrap().chars().count(), MAX_ANSWER_CHARS);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn partial_items_load_and_bad_files_are_kept() {
        let dir = temp_dir("history-bad");
        std::fs::write(
            dir.join(FILE),
            r#"[{"id": "x", "title": "Open Notepad", "started_at": 5, "extra": true},
                {"title": "no id"}, 7, {"id": "y", "steps": null, "started_at": 9}]"#,
        )
        .unwrap();
        let h = History::load_from(&dir);
        let ids: Vec<_> = h.items().iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["y", "x"]);
        assert_eq!(h.items()[1].title, "Open Notepad");

        std::fs::write(dir.join(FILE), b"{not json").unwrap();
        assert!(History::load_from(&dir).items().is_empty());
        assert_eq!(std::fs::read(dir.join("history.json.bad")).unwrap(), b"{not json");
        std::fs::write(dir.join(FILE), b"{\"items\": []}").unwrap();
        assert!(History::load_from(&dir).items().is_empty());
        assert_eq!(std::fs::read(dir.join("history.json.bad")).unwrap(), b"{\"items\": []}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
