//! The safety settings' seal (S14c). `settings.json` is a plain file the
//! agent could edit without touching a Heffy window (Explorer and Notepad in
//! Drive mode): "Ask before risky actions" off, Drive allowed, another model,
//! the model seeing Heffy. Every save by the app writes, next to the
//! settings, a keyed fingerprint (HMAC-SHA256) of the fields that weaken
//! safety; the key is a random value in Windows Credential Manager
//! (`<service>/SETTINGS_SEAL`), which a file edit cannot reach.
//!
//! At start a fingerprint that does not match (or is missing while the key
//! exists) means the file was changed outside the app: those fields go back
//! to their safe values and the panel says which ones. The first start of a
//! version with the seal (no key yet) seals what it finds.
#![allow(dead_code)]

use crate::contracts::Settings;
use serde_json::{Value, json};

/// The fingerprint's field in settings.json.
pub const FIELD: &str = "safety_seal";
const LABEL: &[u8] = b"heffy settings seal v2\n";
/// The seal before the wake word joined it (S18): still read, never written.
const LABEL_V1: &[u8] = b"heffy settings seal v1\n";

/// The sealed fields, in a fixed order: every field `weakens_safety` looks
/// at, plus where the voice goes and the planner's memory, and the wake
/// word (S18).
fn sealed(s: &Settings) -> Value {
    let mut v = sealed_v1(s);
    if let Some(a) = v.as_array_mut() {
        a.push(json!(["wake_on", s.wake_on]));
        a.push(json!(["wake_word", s.wake_word]));
        a.push(json!(["wake_sensitivity", s.wake_sensitivity]));
    }
    v
}

/// What the seal covered before the wake word joined it.
fn sealed_v1(s: &Settings) -> Value {
    json!([
        ["confirm_risky", s.confirm_risky],
        ["drive_consent", s.drive_consent],
        ["mode", s.mode],
        ["provider", s.provider],
        ["decider", s.decider],
        ["live_provider", s.live_provider],
        ["brain_url", s.brain_url],
        ["auto_start_brain", s.auto_start_brain],
        ["see_freefall", s.see_freefall],
        ["capture_mode", s.capture_mode],
        ["private_app", s.private_app],
        ["disclosure_accepted", s.disclosure_accepted],
        ["stt", s.stt],
        ["voice_local", s.voice_local],
        ["speech_model", s.speech_model],
        ["memory_enabled", s.memory_enabled],
    ])
}

/// Hex HMAC-SHA256 of the sealed fields under `key`.
pub fn fingerprint(key: &str, s: &Settings) -> Result<String, String> {
    mac(key, LABEL, &sealed(s))
}

/// The seal as the version before the wake word wrote it.
fn fingerprint_v1(key: &str, s: &Settings) -> Result<String, String> {
    mac(key, LABEL_V1, &sealed_v1(s))
}

fn mac(key: &str, label: &[u8], fields: &Value) -> Result<String, String> {
    let mut msg = label.to_vec();
    msg.extend(fields.to_string().as_bytes());
    let mac = crate::owner::hmac_sha256(key.as_bytes(), &msg)?;
    Ok(mac.iter().map(|b| format!("{b:02x}")).collect())
}

/// `s` with the wake word fields at their safe values (off, the default
/// name, normal), and whether any changed.
fn safe_wake(s: &mut Settings) -> bool {
    let d = Settings::default();
    let differs = s.wake_on != d.wake_on || s.wake_word != d.wake_word || s.wake_sensitivity != d.wake_sensitivity;
    s.wake_on = d.wake_on;
    s.wake_word = d.wake_word;
    s.wake_sensitivity = d.wake_sensitivity;
    differs
}

/// `s` with every sealed field at its safe value, and the names of the
/// ones that changed. Safe is the default, except that a Private-mode
/// setting stays Private (the whole screen is not safer) with no app chosen.
pub fn safe(s: &Settings) -> (Settings, Vec<&'static str>) {
    let d = Settings::default();
    let mut out = s.clone();
    let mut changed = Vec::new();
    let mut set = |name: &'static str, differs: bool| {
        if differs && !changed.contains(&name) {
            changed.push(name);
        }
    };
    set("\u{201C}Ask before risky actions\u{201D}", s.confirm_risky != d.confirm_risky);
    set("Drive mode", s.drive_consent != d.drive_consent || s.mode != d.mode);
    set("the model", s.provider != d.provider || s.decider != d.decider || s.live_provider != d.live_provider);
    set("the brain", s.brain_url != d.brain_url || s.auto_start_brain != d.auto_start_brain);
    set("what the model sees", s.see_freefall != d.see_freefall);
    set("the Private app", s.private_app.is_some());
    set("screen sharing", s.disclosure_accepted != d.disclosure_accepted);
    set("where your voice goes", s.stt != d.stt || s.voice_local != d.voice_local || s.speech_model != d.speech_model);
    set("memory", s.memory_enabled != d.memory_enabled);
    out.confirm_risky = d.confirm_risky;
    out.drive_consent = d.drive_consent;
    out.mode = d.mode.clone();
    out.provider = d.provider.clone();
    out.decider = d.decider.clone();
    out.live_provider = d.live_provider.clone();
    out.brain_url = d.brain_url.clone();
    out.auto_start_brain = d.auto_start_brain;
    out.see_freefall = d.see_freefall;
    out.private_app = None;
    out.disclosure_accepted = d.disclosure_accepted;
    out.stt = d.stt.clone();
    out.voice_local = d.voice_local;
    out.speech_model = d.speech_model.clone();
    out.memory_enabled = d.memory_enabled;
    if safe_wake(&mut out) {
        changed.push("the wake word");
    }
    (out, changed)
}

/// What the start-up check decided.
#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    /// The seal matches (or nothing to check: no file yet).
    Kept,
    /// First start with a seal: the file is sealed as it is.
    Sealed,
    /// Changed outside the app: the safe settings and what was reset.
    Reset(Settings, Vec<&'static str>),
}

/// Decide at start. `key`: the seal key and whether it was just created
/// (None: Credential Manager failed, nothing can be checked, so the safe
/// values are used). `seal`: the fingerprint in the file, `file`: whether
/// a settings file exists.
pub fn check(s: &Settings, seal: Option<&str>, file: bool, key: Option<(&str, bool)>) -> Check {
    let Some((key, created)) = key else {
        let (safe, changed) = safe(s);
        return if changed.is_empty() { Check::Kept } else { Check::Reset(safe, changed) };
    };
    if !file {
        return Check::Kept;
    }
    let fits = |f: &str, want: Result<String, String>| want.is_ok_and(|want| crate::owner::proofs_match(&want, f));
    match seal {
        None if created => Check::Sealed,
        Some(f) if fits(f, fingerprint(key, s)) => Check::Kept,
        // S18: sealed before the wake word joined: what it covered is the
        // person's; the wake word fields it did not cover go back to safe.
        Some(f) if fits(f, fingerprint_v1(key, s)) => {
            let mut out = s.clone();
            if safe_wake(&mut out) { Check::Reset(out, vec!["the wake word"]) } else { Check::Sealed }
        }
        _ => {
            let (safe, changed) = safe(s);
            if changed.is_empty() { Check::Sealed } else { Check::Reset(safe, changed) }
        }
    }
}

/// The notice for a reset.
pub fn notice(changed: &[&str]) -> String {
    format!(
        "Heffy's settings file was changed outside Heffy, so these went back to their safe values: {}. Set them again in Settings if you changed them yourself.",
        changed.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";

    fn mine() -> Settings {
        Settings {
            provider: "openai:gpt-5.5".into(),
            mode: "drive".into(),
            drive_consent: true,
            ..Settings::default()
        }
    }

    /// S14c: the agent edits settings.json (Explorer, Notepad): the next
    /// start notices and goes back to the safe values, naming them.
    #[test]
    fn an_edit_outside_the_app_resets_the_safety_settings() {
        let s = mine();
        let seal = fingerprint(KEY, &s).unwrap();
        assert_eq!(seal.len(), 64);
        assert_eq!(check(&s, Some(&seal), true, Some((KEY, false))), Check::Kept);
        // Non-safety fields are not sealed: the person's other choices stay.
        let mut cosmetic = s.clone();
        cosmetic.voice_rate = 1.4;
        cosmetic.show_buddy = false;
        assert_eq!(check(&cosmetic, Some(&seal), true, Some((KEY, false))), Check::Kept);
        for edit in [
            |s: &mut Settings| s.confirm_risky = false,
            |s: &mut Settings| s.see_freefall = true,
            |s: &mut Settings| s.decider = "openai:x".into(),
            |s: &mut Settings| s.stt = "evil:stt".into(),
            |s: &mut Settings| s.memory_enabled = false,
            |s: &mut Settings| s.brain_url = "ws://127.0.0.1:9/v1/session".into(),
        ] {
            let mut t = s.clone();
            edit(&mut t);
            match check(&t, Some(&seal), true, Some((KEY, false))) {
                Check::Reset(safe, changed) => {
                    assert!(safe.confirm_risky && !safe.drive_consent && !safe.see_freefall);
                    assert_eq!(safe.mode, "dry-run");
                    assert_eq!(safe.provider, Settings::default().provider);
                    assert!(changed.contains(&"Drive mode") && changed.contains(&"the model"), "{changed:?}");
                    assert_eq!(safe.voice_rate, t.voice_rate, "the rest stays");
                }
                other => panic!("{other:?}"),
            }
        }
        // The seal removed while the key exists is an edit too.
        assert!(matches!(check(&s, None, true, Some((KEY, false))), Check::Reset(..)));
        // A seal for other values, or under another key, does not fit.
        assert!(matches!(check(&s, Some(&fingerprint(KEY, &Settings::default()).unwrap()), true, Some((KEY, false))), Check::Reset(..)));
        assert!(matches!(check(&s, Some(&seal), true, Some(("other", false))), Check::Reset(..)));
    }

    /// S18: the wake word is a safety setting: turned on, another name or a
    /// higher sensitivity written into the file goes back to off, Heffy,
    /// normal at the next start.
    #[test]
    fn the_wake_word_is_sealed_too() {
        let s = Settings { wake_on: true, wake_word: "Jarvis".into(), wake_sensitivity: "low".into(), ..mine() };
        let seal = fingerprint(KEY, &s).unwrap();
        assert_eq!(check(&s, Some(&seal), true, Some((KEY, false))), Check::Kept);
        for edit in [
            |s: &mut Settings| s.wake_on = false,
            |s: &mut Settings| s.wake_word = "Friday".into(),
            |s: &mut Settings| s.wake_sensitivity = "high".into(),
        ] {
            let mut t = s.clone();
            edit(&mut t);
            match check(&t, Some(&seal), true, Some((KEY, false))) {
                Check::Reset(safe, changed) => {
                    assert!(changed.contains(&"the wake word"), "{changed:?}");
                    assert!(!safe.wake_on);
                    assert_eq!(safe.wake_word, Settings::default().wake_word);
                    assert_eq!(safe.wake_sensitivity, "normal");
                }
                other => panic!("{other:?}"),
            }
        }
    }

    /// S18: a file sealed by the version before the wake word joined the
    /// seal still fits for what that seal covered; the wake word fields it
    /// did not cover go back to safe if they are not, and it is sealed anew.
    #[test]
    fn a_seal_from_before_the_wake_word_still_fits() {
        let s = mine();
        let old = fingerprint_v1(KEY, &s).unwrap();
        assert_eq!(check(&s, Some(&old), true, Some((KEY, false))), Check::Sealed);
        let on = Settings { wake_on: true, ..s.clone() };
        match check(&on, Some(&old), true, Some((KEY, false))) {
            Check::Reset(safe, changed) => {
                assert_eq!(changed, ["the wake word"]);
                assert!(!safe.wake_on);
                assert_eq!((safe.mode.as_str(), safe.drive_consent), ("drive", true), "the rest the old seal covered stays");
            }
            other => panic!("{other:?}"),
        }
        let mut edited = s.clone();
        edited.confirm_risky = false;
        assert!(matches!(check(&edited, Some(&old), true, Some((KEY, false))), Check::Reset(..)));
    }

    #[test]
    fn first_start_seals_and_no_key_means_safe_values() {
        let s = mine();
        assert_eq!(check(&s, None, true, Some((KEY, true))), Check::Sealed, "an older version's file");
        assert_eq!(check(&s, None, false, Some((KEY, true))), Check::Kept, "no file yet");
        assert!(matches!(check(&s, Some("x"), true, None), Check::Reset(..)), "Credential Manager failed");
        assert_eq!(check(&Settings::default(), None, true, None), Check::Kept, "already safe");
        // Private stays Private, without an app the file chose.
        let p = Settings { capture_mode: "private".into(), private_app: Some("bank".into()), ..Settings::default() };
        let (safe, changed) = safe(&p);
        assert_eq!(safe.capture_mode, "private");
        assert_eq!(safe.private_app, None);
        assert_eq!(changed, ["the Private app"]);
        assert!(notice(&changed).contains("the Private app"));
    }
}
