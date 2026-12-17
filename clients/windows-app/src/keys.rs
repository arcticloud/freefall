//! Provider API keys in Windows Credential Manager. Work package C.
//!
//! One generic credential per key: target `<service>/<ENV_NAME>`
//! (`dev.heffy.app/OPENROUTER_API_KEY`), user name the env name, the key as
//! a UTF-8 blob, persisted for this user on this computer
//! (`CRED_PERSIST_LOCAL_MACHINE`: not roamed to other PCs). Keys leave here
//! only for the brain the app starts, as that process's environment; the
//! panel sees [`KeyStatus`] (set or not), never a value.
#![allow(dead_code)]

use crate::contracts::{KEY_ENVS, KeyStatus};

/// Generic credentials, target `<service>/<ENV_NAME>`; service defaults to
/// `dev.heffy.app` (`FREEFALL_KEYCHAIN_SERVICE` overrides it, for tests, in
/// debug builds only: S7h).
pub struct KeyStore {
    service: String,
}

pub const DEFAULT_SERVICE: &str = "dev.heffy.app";

/// The credential service: the test override counts only in a debug build,
/// so nothing in the environment swaps a release build's key set.
pub fn service_from(var: Option<String>, debug: bool) -> String {
    var.filter(|s| debug && !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SERVICE.into())
}

impl Default for KeyStore {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyStore {
    pub fn new() -> Self {
        Self::with_service(&service_from(
            std::env::var("FREEFALL_KEYCHAIN_SERVICE").ok(),
            cfg!(debug_assertions),
        ))
    }

    pub fn with_service(service: &str) -> Self {
        KeyStore {
            service: service.trim().to_string(),
        }
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    fn target(&self, env: &str) -> String {
        format!("{}/{}", self.service, env)
    }

    /// The saved key, or None (not saved, unreadable, or not a key name).
    pub fn get(&self, env: &str) -> Option<String> {
        if !valid_env(env) {
            return None;
        }
        imp::read(&self.target(env)).filter(|v| !v.is_empty())
    }

    /// Saves (or replaces) a key. Surrounding whitespace is dropped (a pasted
    /// key often ends in a newline); an empty value deletes the key.
    pub fn set(&self, env: &str, value: &str) -> Result<(), String> {
        if !valid_env(env) {
            return Err(format!("{env} is not an API key name"));
        }
        let value = value.trim();
        if value.is_empty() {
            return self.delete(env);
        }
        if value.chars().any(char::is_control) {
            return Err("The key has a line break or other control character in it. Paste it again.".into());
        }
        // Credential Manager's limit for a generic blob is 5 * 512 bytes.
        if value.len() > 2560 {
            return Err("That is too long to be an API key.".into());
        }
        imp::write(&self.target(env), env, value.as_bytes())
    }

    /// Forgets a key. Deleting a key that is not saved is fine.
    pub fn delete(&self, env: &str) -> Result<(), String> {
        if !valid_env(env) {
            return Err(format!("{env} is not an API key name"));
        }
        imp::delete(&self.target(env))
    }

    /// The settings seal's key (S14c, [`crate::seal`]): read, or made and
    /// saved on first use. True when it was just made.
    pub fn seal_key(&self) -> Result<(String, bool), String> {
        let target = self.target(SEAL_ENV);
        if let Some(k) = imp::read(&target).filter(|v| v.len() >= 32) {
            return Ok((k, false));
        }
        let k = crate::owner::new_token()?;
        imp::write(&target, SEAL_ENV, k.as_bytes())?;
        Ok((k, true))
    }

    /// Which of the app's keys are saved. Never a value.
    pub fn status(&self) -> Vec<KeyStatus> {
        KEY_ENVS
            .iter()
            .map(|env| KeyStatus {
                env: (*env).to_string(),
                set: self.get(env).is_some(),
            })
            .collect()
    }

    /// The saved keys among `envs`, as (env name, value), for the brain's
    /// environment. Missing ones are left out.
    pub fn values(&self, envs: &[&str]) -> Vec<(String, String)> {
        envs.iter()
            .filter_map(|env| self.get(env).map(|v| ((*env).to_string(), v)))
            .collect()
    }
}

/// The credential that holds the settings seal's key (never an API key,
/// never handed to the brain).
pub const SEAL_ENV: &str = "SETTINGS_SEAL";

/// Upper-case env name ending in `_API_KEY` (every key the brain reads).
fn valid_env(env: &str) -> bool {
    env.len() <= 64
        && env.ends_with("_API_KEY")
        && env.len() > "_API_KEY".len()
        && env
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{ERROR_NOT_FOUND, WIN32_ERROR};
    use windows::Win32::Security::Credentials::{
        CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
        CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn not_found(e: &windows::core::Error) -> bool {
        WIN32_ERROR::from_error(e) == Some(ERROR_NOT_FOUND)
    }

    pub fn read(target: &str) -> Option<String> {
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe { CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut cred) }.ok()?;
        if cred.is_null() {
            return None;
        }
        unsafe {
            let c = &*cred;
            let blob = if c.CredentialBlob.is_null() || c.CredentialBlobSize == 0 {
                &[][..]
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
            };
            let value = String::from_utf8(blob.to_vec()).ok();
            // Wipe the copy Windows handed us before it is freed.
            if !c.CredentialBlob.is_null() {
                std::ptr::write_bytes(c.CredentialBlob, 0, c.CredentialBlobSize as usize);
            }
            CredFree(cred as *const _);
            value
        }
    }

    pub fn write(target: &str, user: &str, value: &[u8]) -> Result<(), String> {
        let mut target_w = wide(target);
        let mut user_w = wide(user);
        let mut blob = value.to_vec();
        let cred = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target_w.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: PWSTR(user_w.as_mut_ptr()),
            ..Default::default()
        };
        let result = unsafe { CredWriteW(&cred, 0) };
        blob.iter_mut().for_each(|b| *b = 0);
        result.map_err(|e| format!("Windows could not save the key in Credential Manager: {}", e.message()))
    }

    pub fn delete(target: &str) -> Result<(), String> {
        match unsafe { CredDeleteW(&HSTRING::from(target), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(()),
            Err(e) if not_found(&e) => Ok(()),
            Err(e) => Err(format!(
                "Windows could not remove the key from Credential Manager: {}",
                e.message()
            )),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn read(_target: &str) -> Option<String> {
        None
    }
    pub fn write(_target: &str, _user: &str, _value: &[u8]) -> Result<(), String> {
        Err("keys are kept in Windows Credential Manager".into())
    }
    pub fn delete(_target: &str) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S7h: a release build always uses its own key set.
    #[test]
    fn the_service_override_counts_in_debug_builds_only() {
        assert_eq!(service_from(Some("ai.freefall.test".into()), true), "ai.freefall.test");
        assert_eq!(service_from(Some("evil.other".into()), false), DEFAULT_SERVICE);
        assert_eq!(service_from(Some("  ".into()), true), DEFAULT_SERVICE);
        assert_eq!(service_from(None, true), DEFAULT_SERVICE);
    }

    #[test]
    fn only_api_key_names_are_accepted() {
        assert!(valid_env("OPENROUTER_API_KEY"));
        assert!(valid_env("AI_GATEWAY_API_KEY"));
        assert!(!valid_env("_API_KEY"));
        assert!(!valid_env("openrouter_api_key"));
        assert!(!valid_env("PATH"));
        assert!(!valid_env("X/../Y_API_KEY"));
        let store = KeyStore::with_service("ai.freefall.test-names");
        assert!(store.set("PATH", "x").is_err());
        assert_eq!(store.get("PATH"), None);
    }

    /// A throwaway service so the user's own keys are never touched.
    #[cfg(windows)]
    fn test_store() -> KeyStore {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        KeyStore::with_service(&format!("ai.freefall.test-{}-{nonce}", std::process::id()))
    }

    #[cfg(windows)]
    #[test]
    fn credential_manager_round_trip() {
        let store = test_store();
        let env = "OPENROUTER_API_KEY";
        assert_eq!(store.get(env), None);
        assert!(store.status().iter().all(|k| !k.set));

        store.set(env, "  sk-test-\u{e9}\u{4e2d}-value\n").unwrap();
        assert_eq!(
            store.get(env).as_deref(),
            Some("sk-test-\u{e9}\u{4e2d}-value"),
            "UTF-8 blob, trimmed"
        );
        let status = store.status();
        assert_eq!(status.len(), KEY_ENVS.len());
        assert!(status.iter().any(|k| k.env == env && k.set));
        assert!(status.iter().filter(|k| k.env != env).all(|k| !k.set));
        let json = serde_json::to_string(&status).unwrap();
        assert!(!json.contains("sk-test"), "status never carries a value");
        assert_eq!(
            store.values(&[env, "OPENAI_API_KEY"]),
            [(env.to_string(), "sk-test-\u{e9}\u{4e2d}-value".to_string())]
        );

        store.set(env, "replaced-value").unwrap();
        assert_eq!(store.get(env).as_deref(), Some("replaced-value"));
        assert!(store.set(env, "two\nlines").is_err());

        store.delete(env).unwrap();
        assert_eq!(store.get(env), None);
        store.delete(env).unwrap(); // already gone: fine

        store.set(env, "again").unwrap();
        store.set(env, "   ").unwrap(); // empty deletes
        assert_eq!(store.get(env), None);

        // S14c: the seal key is made once, then read back; not an API key.
        let (k, made) = store.seal_key().unwrap();
        assert!(made && k.len() == 64);
        assert_eq!(store.seal_key().unwrap(), (k, false));
        assert_eq!(store.get(SEAL_ENV), None, "never listed or handed out as a key");
        imp::delete(&store.target(SEAL_ENV)).unwrap();
    }
}
