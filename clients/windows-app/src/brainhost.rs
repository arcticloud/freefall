//! Starts and keeps the brain: the bundled one next to the app, or
//! `freefall` from PATH in a dev checkout. Keys from Credential Manager go in
//! its environment only; an owner token proves the brain is ours. Work
//! package C (with `clients/windows/src/brain.rs`).
#![allow(dead_code)]

use crate::contracts::{BrainView, Settings};

pub struct BrainHost;

impl BrainHost {
    pub fn new() -> Self {
        BrainHost
    }
    /// Starts the brain for these settings and keys unless ours already runs
    /// with the same ones; restarts it when they changed.
    pub fn ensure(&mut self, _s: &Settings, _keys: &[(String, String)]) -> BrainView {
        BrainView::default()
    }
    pub fn stop(&mut self) {}
}
