//! The settings schema version and its migration chain (issue 7).
//!
//! Every settings document — `settings.json` and the safety copy in
//! Credential Manager — carries a `schema_version`. A document without the
//! field, or with the 0 an unstamped write leaves, is version 1: everything
//! before 0.2.6. The chain runs once, before the controller reads the
//! settings, on the values the protected copy vouches for, and stamps both
//! documents when it ran. A profile whose "keep the file's values?"
//! question is still open waits, as the one-off migration of 0.2.5 did; a
//! corrupted copy is left as it is.
//!
//! A step only changes what the schema changed: it never lowers a safety
//! setting, never writes a key and never touches Credential Manager beyond
//! Heffy's own settings copy. A document from a version newer than this
//! build is left alone entirely: the profile runs with the protected copy's
//! values and one log line says so.

use crate::contracts::Settings;
use serde_json::Value;

/// The schema this build writes: one more than the steps the chain has.
pub const CURRENT: u32 = 1 + STEPS.len() as u32;

/// A step: turns a document of version `i + 1` into `i + 2`, changing only
/// the fields the schema changed.
type Step = fn(&mut Settings);

/// The chain, in order. Step 1 (everything before 0.2.6 → 0.2.6) is the
/// acting default of 0.2.5: [`crate::seal::acting_default`]. A later schema
/// appends its step here and bumps [`CURRENT`] with it.
const STEPS: &[Step] = &[step_acting_default];

fn step_acting_default(s: &mut Settings) {
    if let Some(moved) = crate::seal::acting_default(s) {
        *s = moved;
    }
}

/// The schema version of a raw document (the file's JSON or the protected
/// copy's JSON): its `schema_version` field. No field — or the 0 a write
/// before the chain ran leaves — is version 1.
pub fn version_of(raw: &Value) -> u32 {
    match raw.get("schema_version").and_then(Value::as_u64) {
        None | Some(0) => 1,
        Some(v) => u32::try_from(v).unwrap_or(u32::MAX),
    }
}

/// Whether any document is from a version this build does not know: the
/// chain then runs nothing and writes nothing.
pub fn future(file_raw: Option<&Value>, seal_raw: Option<&Value>) -> bool {
    [file_raw, seal_raw].into_iter().flatten().any(|raw| version_of(raw) > CURRENT)
}

/// What the start of the app does with the settings schema.
#[derive(Clone, Debug, PartialEq)]
pub struct Migration {
    /// The settings after the chain ran. None: nothing to run (the profile
    /// is at the current schema, or a document is from a newer one).
    pub settings: Option<Settings>,
    /// The schema versions the steps brought the profile through.
    pub ran: Vec<u32>,
    /// A document is newer than this build: nothing ran, nothing was
    /// written, and `version` is the newest version seen.
    pub future: bool,
    /// The profile's schema version as the chain saw it.
    pub version: u32,
}

/// The schema version that 0.2.5's one-off migration brought a profile to:
/// the sealed `acting_default` flag says it ran, so such a profile is at
/// least here even before it carries a stamp.
const ONE_OFF_VERSION: u32 = 2;

/// The chain at the start of the app. `settings` is what the controller
/// would run with: the protected copy's values over the file's, so the
/// steps decide on the values the copy vouches for. The chain runs only
/// while the profile is below [`CURRENT`], and a restart does not run a
/// step again: the stamped documents say the chain was here.
pub fn at_start(settings: &Settings, file_raw: Option<&Value>, seal_raw: Option<&Value>) -> Migration {
    if future(file_raw, seal_raw) {
        let version = [file_raw, seal_raw].into_iter().flatten().map(version_of).max().unwrap_or(CURRENT);
        return Migration { settings: None, ran: Vec::new(), future: true, version };
    }
    // The protected copy decides the profile's version when it was read;
    // the chain only runs for a profile whose copy was readable, which the
    // caller guards.
    let mut version = seal_raw.map_or(1, version_of);
    if version <= 1 && settings.acting_default {
        version = ONE_OFF_VERSION;
    }
    if version >= CURRENT {
        return Migration { settings: None, ran: Vec::new(), future: false, version };
    }
    let mut s = settings.clone();
    let mut ran = Vec::new();
    for (i, step) in STEPS.iter().enumerate().skip(version as usize - 1) {
        step(&mut s);
        ran.push(i as u32 + 2);
    }
    s.schema_version = CURRENT;
    Migration { settings: Some(s), ran, future: false, version }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_document_without_the_stamp_is_version_one() {
        assert_eq!(version_of(&json!({})), 1);
        assert_eq!(version_of(&json!({"mode": "background"})), 1);
        assert_eq!(version_of(&json!({"schema_version": 0})), 1, "0 is an unstamped write");
        assert_eq!(version_of(&json!({"schema_version": 1})), 1);
        assert_eq!(version_of(&json!({"schema_version": 2})), 2);
        assert_eq!(version_of(&json!({"schema_version": 99})), 99);
    }

    #[test]
    fn a_version_one_profile_runs_the_chain_once_and_the_restart_runs_nothing() {
        let v1 = json!({"mode": "dry-run"});
        let s = Settings::default();
        let first = at_start(&s, Some(&v1), Some(&v1));
        assert_eq!(first.ran, vec![CURRENT]);
        assert_eq!(first.settings.as_ref().unwrap().schema_version, CURRENT);
        // The stamped documents: the second run is a no-op.
        let stamped = json!({"schema_version": CURRENT});
        let second = at_start(&s, Some(&stamped), Some(&stamped));
        assert_eq!(second, Migration { settings: None, ran: Vec::new(), future: false, version: CURRENT });
    }

    #[test]
    fn a_profile_025_already_moved_is_current_until_a_later_step_comes() {
        // 0.2.5's one-off wrote its flag but no stamp (an older copy of
        // this very file): a restart must not run its step again.
        let v1 = json!({"schema_version": 0});
        let mut s = Settings::default();
        s.acting_default = true;
        assert_eq!(at_start(&s, Some(&v1), Some(&v1)).settings, None, "nothing to run");
    }

    #[test]
    fn a_future_version_runs_nothing() {
        let v99 = json!({"schema_version": 99});
        let m = at_start(&Settings::default(), Some(&v99), Some(&v99));
        assert!(m.future && m.settings.is_none() && m.ran.is_empty());
        // The chain never downgrades a stamp, whatever the other document says.
        assert!(future(Some(&v99), None) && future(None, Some(&v99)));
    }
}
