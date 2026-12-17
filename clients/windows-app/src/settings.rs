//! Settings at `%APPDATA%\Freefall\settings.json`. Work package C.
#![allow(dead_code)]

use crate::contracts::Settings;
use std::path::PathBuf;

/// `%APPDATA%\Freefall`, created on first use.
pub fn data_dir() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("Freefall")
}

pub fn load() -> Settings {
    Settings::default()
}

pub fn save(_s: &Settings) -> Result<(), String> {
    Err("settings not implemented yet (WP-C)".into())
}
