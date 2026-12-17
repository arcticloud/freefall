//! Task history at `%APPDATA%\Freefall\history.json`. Work package C.
//!
//! A JSON array of [`HistoryItem`]s, newest first, at most [`CAP`]. Saved
//! atomically like the settings; an item with fields missing gets their
//! defaults, an item that cannot be read is skipped, and a file that is not
//! a JSON array is kept as `history.json.bad`.
#![allow(dead_code)]

use crate::contracts::HistoryItem;
use crate::settings::{data_dir, read_json, set_aside, write_json};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const FILE: &str = "history.json";
/// Items kept.
pub const CAP: usize = 200;

pub struct History {
    items: Vec<HistoryItem>,
    path: PathBuf,
}

impl Default for History {
    fn default() -> Self {
        History {
            items: Vec::new(),
            path: data_dir().join(FILE),
        }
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
        History { items, path }
    }

    /// Adds or replaces (same id) an item, newest first, keeps the last 200.
    pub fn upsert(&mut self, item: HistoryItem) {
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

    pub fn save(&self) -> Result<(), String> {
        write_json(&self.path, &self.items)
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
