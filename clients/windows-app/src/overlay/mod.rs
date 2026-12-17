//! The companion overlay: buddy cursor, status pill, mic rings, bubbles,
//! drawings and the confirmation pill. Work package D.
#![allow(dead_code)]

use crate::contracts::{OverlayCmd, UiAction};
use std::sync::mpsc::Sender;

/// Commands go to the overlay thread; cheap to clone.
#[derive(Clone)]
pub struct OverlayHandle {
    tx: Sender<OverlayCmd>,
}

impl OverlayHandle {
    pub fn send(&self, cmd: OverlayCmd) {
        let _ = self.tx.send(cmd);
    }
}

/// Starts the overlay thread. User answers to confirmations come back on
/// `actions` as `UiAction::ConfirmReply`.
pub fn spawn(_actions: Sender<UiAction>) -> Result<OverlayHandle, String> {
    Err("overlay not implemented yet (WP-D)".into())
}

pub fn demo() -> Result<(), String> {
    Err("--overlay-demo not implemented yet (WP-D)".into())
}
