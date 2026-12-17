//! Microphone capture and voice playback (WASAPI). Work package B.
//!
//! - `mic()`: a [`MicSource`] giving 24 kHz mono PCM16 in 40 ms chunks.
//! - `voice()`: a [`VoiceSink`] that plays the brain's kind-3 audio.
//! - `list_inputs()`: capture endpoints as (id, friendly name).
//! - `Speaker`: reads `say` text aloud with a Windows voice.
#![allow(dead_code)]

use crate::contracts::{MicSource, VoiceSink};

pub fn mic() -> Box<dyn MicSource> {
    unimplemented!("audio::mic (WP-B)")
}

pub fn voice() -> Result<Box<dyn VoiceSink>, String> {
    Err("audio::voice not implemented yet (WP-B)".into())
}

pub fn list_inputs() -> Vec<(String, String)> {
    Vec::new()
}

pub fn mic_test() -> Result<(), String> {
    Err("--mic-test not implemented yet (WP-B)".into())
}
