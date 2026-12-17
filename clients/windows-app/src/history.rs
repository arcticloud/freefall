//! Task history at `%APPDATA%\Freefall\history.json`. Work package C.
#![allow(dead_code)]

use crate::contracts::HistoryItem;

#[derive(Default)]
pub struct History {
    items: Vec<HistoryItem>,
}

impl History {
    pub fn load() -> Self {
        History::default()
    }
    /// Adds or replaces (same id) an item, newest first, keeps the last 200.
    pub fn upsert(&mut self, _item: HistoryItem) {}
    pub fn items(&self) -> &[HistoryItem] {
        &self.items
    }
    pub fn save(&self) -> Result<(), String> {
        Ok(())
    }
}
