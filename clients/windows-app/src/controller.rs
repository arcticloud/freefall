//! The app's state machine, the port of macOS `AppState`. Work package F
//! (after A–E land): settings → brain host → session thread (core driver) →
//! events to the panel and overlay; hotkeys and panel actions back to the
//! session.
#![allow(dead_code)]

pub fn run(_args: &[String]) -> Result<(), String> {
    Err("controller not implemented yet (WP-F)".into())
}
