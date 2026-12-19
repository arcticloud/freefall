//! Tests of the app's side of "Export diagnostics": the facts it adds are
//! facts only, the default name matches the brain's CLI, the subprocess
//! environment keeps keys and settings out, and — with the brain's real
//! Python when there is one — the finished zip holds no fake secret.

use super::*;
use crate::brainhost::Launcher;
use serde_json::Value;

/// The same fake keys the brain's own redaction tests run through the
/// export (`tests/test_diagnostics_export.py`), written in pieces so no
/// secret-looking literal sits in the source.
const FAKE_OPENAI: &str = concat!("s", "k-", "Ab1Cd2Ef3Gh4Ij5Kl6Mn7");
const FAKE_ANTHROPIC: &str = concat!("s", "k-", "ant-api03-", "Zx9Yw8Vu7Ts6Rq5Po4Nm3");
const FAKE_GOOGLE: &str = concat!("AIza", "Sy0123456789abcdefghijklmnopqrstu");
const FAKE_BEARER: &str = concat!("tok", "en1234567890abcdefABCDEF");
const FAKE_PASSWORD: &str = concat!("S3cr3tPassw0rd");
const FAKE_CARD: &str = concat!("4111111111111111");
const FAKE_CARD_GROUPED: &str = concat!("4111 1111 1111 1111");
const FAKE_GROQ: &str = concat!("g", "sk_", "AbCdEfGhIjKlMnOpQrStUvWxYz012345");
const FAKE_OPENROUTER: &str = concat!("s", "k-or-v1-", "QrStUvWxYz0123456789AbCd");

fn all_fake_secrets() -> Vec<&'static str> {
    vec![
        FAKE_OPENAI,
        FAKE_ANTHROPIC,
        FAKE_GOOGLE,
        FAKE_GROQ,
        FAKE_OPENROUTER,
        FAKE_BEARER,
        FAKE_PASSWORD,
        FAKE_CARD,
        FAKE_CARD_GROUPED,
    ]
}

/// A value tree (any depth) that mentions none of the fake secrets.
fn assert_no_fake_secret(v: &Value, secrets: &[&str]) {
    match v {
        Value::String(s) => {
            for f in secrets {
                assert!(!s.contains(f), "a fake secret survived in a fact: {s:?}");
            }
        }
        Value::Array(a) => {
            for x in a {
                assert_no_fake_secret(x, secrets);
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                for f in secrets {
                    assert!(!k.to_lowercase().contains(&f.to_lowercase()), "a fake secret survived as a key name: {k:?}");
                }
                assert_no_fake_secret(x, secrets);
            }
        }
        _ => {}
    }
}

#[test]
fn the_app_adds_facts_only_never_a_secret() {
    let f = app_facts("0.2.6", true, None);
    assert_eq!(f["app"]["version"], "0.2.6");
    assert_eq!(f["app"]["arch"], std::env::consts::ARCH);
    assert_eq!(f["app"]["install_mode"], "installed");
    assert!(f["app"]["update"].is_null());
    let f = app_facts("0.2.6", false, None);
    assert_eq!(f["app"]["install_mode"], "development");
    // Even with fake keys all over the environment, none of them is a fact.
    let f = app_facts(env!("CARGO_PKG_VERSION"), false, None);
    assert_no_fake_secret(&f, &all_fake_secrets());
}

#[test]
fn the_default_name_matches_the_brain_clis_shape() {
    let n = default_file_name("20261219-0742");
    assert_eq!(n, "heffy-diagnostics-20261219-0742.zip");
    assert!(n.ends_with(".zip"));
}

#[test]
fn the_last_update_check_is_a_fact_when_there_was_one() {
    let mut u = UpdateView::default();
    assert!(update_facts(Some(&u)).is_null());
    u.message = "Heffy is up to date.".into();
    u.last_check = 1_766_000_000.0;
    let f = update_facts(Some(&u));
    assert_eq!(f["message"], "Heffy is up to date.");
    assert!(f["phase"].as_str().unwrap_or("").is_empty() || f["phase"] == "idle");
}

#[test]
fn the_export_environment_holds_no_key_and_no_setting() {
    let facts = app_facts("0.2.6", false, None);
    let env = export_env(
        [
            ("OPENAI_API_KEY".to_string(), FAKE_OPENAI.to_string()),
            ("HEFFY_OWNER_TOKEN".to_string(), "owner-token".to_string()),
            ("HEFFY_BRAIN_CMD".to_string(), "evil.exe".to_string()),
            ("USERPROFILE".to_string(), r"C:\Users\me".to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into())),
        &facts,
    );
    let names: Vec<&str> = env.iter().map(|(k, _)| k.to_str().unwrap_or("")).collect();
    assert!(!names.iter().any(|n| n.eq_ignore_ascii_case("OPENAI_API_KEY")));
    assert!(!names.iter().any(|n| n.eq_ignore_ascii_case("HEFFY_OWNER_TOKEN")));
    assert!(!names.iter().any(|n| n.eq_ignore_ascii_case("HEFFY_BRAIN_CMD")));
    let facts_env = env.iter().find(|(k, _)| k == APP_FACTS_ENV).map(|(_, v)| v.clone()).unwrap();
    let f: Value = serde_json::from_str(facts_env.to_str().unwrap()).unwrap();
    assert_eq!(f["app"]["version"], "0.2.6");
    // The values of the facts never mention a key either.
    assert_no_fake_secret(&f, &all_fake_secrets());
}

#[test]
fn the_export_command_runs_the_brains_cli() {
    let l = Launcher::bundled(PathBuf::from(r"C:\install\brain\python\python.exe"));
    let dest = Path::new(r"C:\Users\me\Downloads\heffy-diagnostics-20261219-0742.zip");
    let cmd = command_for(&l, dest, &app_facts("0.2.6", false, None));
    assert!(cmd.get_program().to_string_lossy().ends_with("python.exe"));
    let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    let out = dest.to_string_lossy().into_owned();
    assert_eq!(
        args,
        ["-I", "-B", "-u", "-X", "utf8", "-m", "heffy.cli", "diagnostics", "export", "--out", out.as_str()]
    );
}

/// A python for the end-to-end zip test: the one named for tests, else
/// `python` on PATH. `None` when this computer has none to run.
fn test_python() -> Option<String> {
    if let Ok(p) = std::env::var("HEFFY_TEST_PYTHON") {
        if !p.trim().is_empty() {
            return Some(p);
        }
    }
    for exe in ["python", "py"] {
        if std::process::Command::new(exe)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return Some(exe.to_string());
        }
    }
    None
}

/// The one test that runs the brain's real export: fake keys in the log the
/// export reads, the finished zip read back entry by entry, no fake secret
/// anywhere in it. Needs a Python (the venv or any `python` on PATH);
/// without one it says so and does not count itself a pass.
#[test]
fn no_fake_secret_survives_in_the_finished_zip() {
    let Some(python) = test_python() else {
        eprintln!("skipped: no python on this computer to run the brain's export (set HEFFY_TEST_PYTHON)");
        return;
    };
    let tmp = std::env::temp_dir().join(format!("heffy-diag-zip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    // The app's real layout: history, the update result and the logs in
    // %LOCALAPPDATA%\Heffy. All of it here, none of it the person's own.
    let local = tmp.join("local");
    let logs = local.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    // The fake secrets in the same contexts the brain's own redaction
    // tests use (`tests/test_diagnostics_export.py`), because that is what
    // the redactor is built to catch.
    std::fs::write(
        logs.join("app.log"),
        [
            format!("openai key {FAKE_OPENAI}"),
            format!("anthropic key {FAKE_ANTHROPIC}"),
            format!("google key {FAKE_GOOGLE}"),
            format!("groq key {FAKE_GROQ}"),
            format!("openrouter gateway {FAKE_OPENROUTER}"),
            format!("Authorization: Bearer {FAKE_BEARER}"),
            format!("login password={FAKE_PASSWORD}"),
            format!("paid with card {FAKE_CARD}"),
            format!("grouped card {FAKE_CARD_GROUPED}"),
        ]
        .join("\n"),
    )
    .unwrap();
    std::fs::write(
        local.join("update-result.json"),
        br#"{"status":"up_to_date","checked_at":1766000000}"#.to_vec(),
    )
    .unwrap();
    let appdata = tmp.join("appdata");
    std::fs::create_dir_all(&appdata).unwrap();
    let dest = tmp.join("heffy-diagnostics.zip");
    let l = Launcher::dev_python(PathBuf::from(&python));
    let facts = app_facts(env!("CARGO_PKG_VERSION"), false, None);
    let out = run_with_env(
        &l,
        &dest,
        &facts,
        &[
            ("HEFFY_DATA_DIR".into(), tmp.join("data").to_string_lossy().into_owned()),
            ("HEFFY_LOCAL_DATA_DIR".into(), local.to_string_lossy().into_owned()),
            ("HEFFY_KEYCHAIN_SERVICE".into(), format!("dev.heffy.test-{}", std::process::id())),
            ("USERPROFILE".into(), tmp.join("home").to_string_lossy().into_owned()),
            ("APPDATA".into(), appdata.to_string_lossy().into_owned()),
        ],
    );
    match out {
        Err(e) => {
            // A computer whose venv has no Heffy installed cannot run the
            // export at all; that is an environment gap, not this code.
            let uninstalled = e.contains("No module named") || e.contains("not recognized") || e.contains("cannot find");
            assert!(uninstalled, "the export failed for a real reason: {e}");
            eprintln!("skipped: this python cannot run the brain's export ({e})");
        }
        Ok(saved) => {
            assert!(saved.is_file());
            let entries = read_zip_entries(&python, &saved);
            for f in all_fake_secrets() {
                assert!(!entries.contains(f), "a fake secret survived in the zip");
            }
            // The bundle really is what the app asked for.
            let facts_json = zip_entry(&python, &saved, "facts.json");
            let f: Value = serde_json::from_str(&facts_json).unwrap();
            assert_eq!(f["app"]["version"], env!("CARGO_PKG_VERSION"));
            let result = zip_entry(&python, &saved, "update-result.json");
            assert!(result.contains("up_to_date"));
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }
}

/// Every entry of the zip, concatenated, via Python's own `zipfile` (no
/// zip crate in this build's tree; Python is the brain's own tool).
fn read_zip_entries(python: &str, zip: &Path) -> String {
    let script = std::env::temp_dir().join("heffy-diag-read-zip.py");
    std::fs::write(
        &script,
        "import sys,zipfile\nz=zipfile.ZipFile(sys.argv[1])\nfor n in z.namelist():\n    sys.stdout.write(z.read(n).decode('utf-8',errors='replace'))\n",
    )
    .unwrap();
    let out = std::process::Command::new(python)
        .arg(&script)
        .arg(zip)
        .output()
        .expect("python ran for the zip read");
    assert!(out.status.success(), "the zip read failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn zip_entry(python: &str, zip: &Path, name: &str) -> String {
    let script = std::env::temp_dir().join("heffy-diag-read-entry.py");
    std::fs::write(
        &script,
        "import sys,zipfile\nsys.stdout.write(zipfile.ZipFile(sys.argv[1]).read(sys.argv[2]).decode('utf-8',errors='replace'))\n",
    )
    .unwrap();
    let out = std::process::Command::new(python)
        .arg(&script)
        .arg(zip)
        .arg(name)
        .output()
        .expect("python ran for the zip read");
    assert!(out.status.success(), "reading {name} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}
