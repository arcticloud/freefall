//! Provider API keys in Windows Credential Manager. Work package C.
#![allow(dead_code)]

use crate::contracts::KeyStatus;

/// Generic credentials, target `<service>/<ENV_NAME>`; service defaults to
/// `ai.freefall.app` (`FREEFALL_KEYCHAIN_SERVICE` overrides it, for tests).
pub struct KeyStore {
    service: String,
}

impl KeyStore {
    pub fn new() -> Self {
        KeyStore { service: std::env::var("FREEFALL_KEYCHAIN_SERVICE").unwrap_or_else(|_| "ai.freefall.app".into()) }
    }
    pub fn get(&self, _env: &str) -> Option<String> {
        None
    }
    pub fn set(&self, _env: &str, _value: &str) -> Result<(), String> {
        Err("keys not implemented yet (WP-C)".into())
    }
    pub fn delete(&self, _env: &str) -> Result<(), String> {
        Ok(())
    }
    pub fn status(&self) -> Vec<KeyStatus> {
        Vec::new()
    }
}
