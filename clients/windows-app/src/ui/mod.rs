//! Tray icon, the panel and its pages (WebView2), and global shortcuts.
//! Work package E. The page sources live in `windows-app/ui/`.
#![allow(dead_code)]

use crate::contracts::{AppView, Shortcut, UiAction, Waker};
use std::sync::Arc;
use std::sync::mpsc::Sender;

/// Owns the UI thread: a hidden message window, the tray icon, the WebView2
/// panel window, the talk-key hook and the open-panel hotkey.
pub struct Shell {
    _actions: Sender<UiAction>,
}

impl Shell {
    /// Must run on the thread that will call [`Shell::run`] (STA).
    pub fn new(actions: Sender<UiAction>) -> Result<Shell, String> {
        Ok(Shell { _actions: actions })
    }
    /// Wakes the UI thread so `run`'s tick closure runs soon.
    pub fn waker(&self) -> Arc<dyn Waker> {
        unimplemented!("ui::Shell::waker (WP-E)")
    }
    /// The message loop. `tick` runs on the UI thread after every wake and
    /// at least every 100 ms. Returns when `quit` was called.
    pub fn run(&mut self, _tick: impl FnMut(&mut Shell)) -> Result<(), String> {
        Err("ui not implemented yet (WP-E)".into())
    }
    pub fn render(&mut self, _view: &AppView) {}
    pub fn show_panel(&mut self) {}
    pub fn hide_panel(&mut self) {}
    pub fn show_settings(&mut self) {}
    pub fn show_history(&mut self) {}
    pub fn show_onboarding(&mut self) {}
    /// Registers the talk (press and release) and open-panel shortcuts.
    /// Err names the shortcut another program holds.
    pub fn set_shortcuts(&mut self, _talk: Shortcut, _open: Shortcut) -> Result<(), String> {
        Ok(())
    }
    /// A tray notification.
    pub fn notify(&mut self, _title: &str, _body: &str) {}
    pub fn quit(&mut self) {}
}

pub fn demo() -> Result<(), String> {
    Err("--ui-demo not implemented yet (WP-E)".into())
}

/// Shows a fatal start-up error to someone who has no console.
pub fn fatal(message: &str) {
    eprintln!("freefall-app: {message}");
}
