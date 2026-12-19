//! "Export diagnostics" (Settings > About, issue #6): one zip the person
//! chooses a place for, written by the brain's own export command.
//!
//! The Save-as dialog and the brain's one-shot subprocess run on this
//! module's own thread, so the UI thread only sees the result
//! (`Internal::Diag`). What the app adds to the bundle is facts only — its
//! version, the Windows build, the processor's architecture, how this copy
//! is installed and what the last update check found — never a key, a token
//! or a path into the person's files. The brain's export redacts settings
//! and logs by itself (`heffy diagnostics export`, the C4 bundle); the
//! app's facts ride in through `HEFFY_APP_FACTS` and the brain redacts them
//! once more before it writes `facts.json`. The subprocess runs the way
//! `heffy-brain.cmd` starts the brain: the brain's own Python, isolated,
//! no owner token, no model key, no `HEFFY_*` setting of this app.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::contracts::UpdateView;
use crate::controller::ports::{DiagPort, Internal, Wake};

/// Where the app's facts ride to the brain's export, as one JSON object.
pub const APP_FACTS_ENV: &str = "HEFFY_APP_FACTS";

/// The export finished. `path` set: saved there. `error` set: it failed.
/// Both empty: the person closed the Save-as dialog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiagDone {
    pub path: Option<PathBuf>,
    pub error: Option<String>,
}

/// The non-secret facts of this app, for the bundle's `facts.json`. The
/// brain adds its own (the brain's version, Python, OS) beside them.
pub fn app_facts(version: &str, installed: bool, update: Option<&UpdateView>) -> Value {
    json!({
        "app": {
            "version": version,
            "windows_build": windows_build(),
            "arch": std::env::consts::ARCH,
            "install_mode": if installed { "installed" } else { "development" },
            "update": update_facts(update),
        }
    })
}

/// What the last update check found (`UpdateView`), or `null` when Heffy
/// never checked: only what the panel already shows the person.
fn update_facts(update: Option<&UpdateView>) -> Value {
    match update {
        Some(u) if !u.message.is_empty() || u.last_check > 0.0 => json!({
            "phase": u.phase,
            "version": u.version,
            "message": u.message,
            "last_check": u.last_check,
        }),
        _ => Value::Null,
    }
}

/// Windows' own version line ("10.0.26100.4652"), from the registry's
/// `CurrentVersion` key, or an empty string when it cannot be read (the
/// bundle just says nothing about the build then).
#[cfg(windows)]
fn windows_build() -> String {
    let sub = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let build = reg_string(sub, "CurrentBuild");
    let ubr = reg_string(sub, "UBR");
    if build.is_empty() {
        return String::new();
    }
    match ubr.is_empty() {
        true => format!("10.0.{build}"),
        false => format!("10.0.{build}.{ubr}"),
    }
}

#[cfg(windows)]
fn reg_string(sub: &str, value: &str) -> String {
    // Follows the read in `autostart.rs`: a wide value, up to a line.
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let wide = |v: &str| -> Vec<u16> {
        v.encode_utf16().chain(std::iter::once(0)).collect()
    };
    let key: Vec<u16> = wide(sub);
    let name: Vec<u16> = wide(value);
    let mut buf = [0u16; 256];
    let mut size = (buf.len() as u32) * 2;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as _),
            Some(&mut size),
        )
    };
    if ok.is_ok() {
        let len = (size as usize / 2).min(buf.len());
        String::from_utf16_lossy(&buf[..len])
            .trim_end_matches('\0')
            .to_string()
    } else {
        String::new()
    }
}

#[cfg(not(windows))]
fn windows_build() -> String {
    String::new()
}

/// The default file name the Save-as dialog suggests, from `stamp`
/// (`local_stamp()`'s output).
pub fn default_file_name(stamp: &str) -> String {
    format!("heffy-diagnostics-{stamp}.zip")
}

/// A local `YYYYMMDD-HHMM` stamp from this moment.
#[cfg(windows)]
pub fn local_stamp() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute
    )
}

#[cfg(not(windows))]
pub fn local_stamp() -> String {
    String::new()
}

/// How the export runs: the brain's Python (`-I -B -u -X utf8 -m
/// heffy.cli`) or the developer's (`-B -u -X utf8 -m heffy.cli`). The
/// `heffy` console script is refused: the app's exe is not an export.
pub fn launcher(exe: &Path) -> Result<crate::brainhost::Launcher, String> {
    let l = crate::brainhost::Launcher::find_checked(exe)?;
    let takes_cli_args = l.prefix.iter().rev().take(2).eq(["heffy.cli".to_string(), "-m".to_string()].iter().rev());
    if takes_cli_args {
        Ok(l)
    } else {
        Err("Heffy's export needs the brain's Python next to the app; reinstall Heffy to export diagnostics.".into())
    }
}

/// The export command for `launcher`: `diagnostics export --out <dest>`,
/// with the app's facts in the environment and the brain's isolated
/// environment otherwise (no owner token, no model key, no proxy).
pub fn command_for(launcher: &crate::brainhost::Launcher, dest: &Path, facts: &Value) -> Command {
    let mut cmd = Command::new(&launcher.program);
    cmd.args(&launcher.prefix)
        .args(["diagnostics", "export", "--out"])
        .arg(dest);
    for (k, v) in export_env(std::env::vars_os(), facts) {
        cmd.env(k, v);
    }
    cmd
}

/// The subprocess environment: the app's, cut to the variables the brain
/// and its helpers get (`brainhost::helper_env`), plus the app's facts.
fn export_env(
    base: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    facts: &Value,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let system = heffy_windows::win::system_dirs();
    let mut env = crate::brainhost::helper_env(base, &system);
    if let Ok(text) = serde_json::to_string(facts) {
        env.push((APP_FACTS_ENV.into(), text.into()));
    }
    env
}

/// One export, synchronously. Returns where the zip was written.
pub fn run(launcher: &crate::brainhost::Launcher, dest: &Path, facts: &Value) -> Result<PathBuf, String> {
    run_with_env(launcher, dest, facts, &[])
}

/// [`run`], with extra environment entries (tests pin their own data
/// folders here, so no test touches the person's real ones).
pub fn run_with_env(
    launcher: &crate::brainhost::Launcher,
    dest: &Path,
    facts: &Value,
    extra_env: &[(String, String)],
) -> Result<PathBuf, String> {
    let mut cmd = command_for(launcher, dest, facts);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let (child, _job) =
        heffy_windows::brain::spawn_contained(&mut cmd, 0).map_err(|e| format!("Heffy could not start its export: {e}"))?;
    let out = child
        .wait_with_output()
        .map_err(|e| format!("Heffy's export did not finish: {e}"))?;
    if !out.status.success() {
        let line = String::from_utf8_lossy(&out.stderr);
        let why = line.lines().last().unwrap_or("").trim();
        return Err(format!(
            "Heffy's export stopped (exit code {}){}",
            out.status.code().unwrap_or(1),
            if why.is_empty() { String::new() } else { format!(": {why}") }
        ));
    }
    if !dest.is_file() {
        return Err("Heffy's export finished but wrote no file.".into());
    }
    Ok(dest.to_path_buf())
}

/// The Save-as dialog (Windows, a zip in Downloads to start with).
/// `None`: the person closed it, or this is not Windows.
#[cfg(windows)]
pub fn choose_dest(default_name: &str) -> Option<PathBuf> {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        FOS_DEFAULTNOMINIMODE, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog,
        IShellItem, SIGDN_FILESYSPATH,
    };

    unsafe {
        // A fresh thread of this app: the apartment mode is ours to pick.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let done = (|| -> Option<PathBuf> {
            let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;
            let mut options = dialog.GetOptions().ok()?;
            options |= FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM | FOS_DEFAULTNOMINIMODE;
            dialog.SetOptions(options).ok()?;
            dialog.SetFileName(&HSTRING::from(default_name)).ok()?;
            dialog.SetDefaultExtension(&HSTRING::from("zip")).ok()?;
            if let Some(item) = downloads_item() {
                let _ = dialog.SetFolder(&item);
            }
            dialog.Show(Default::default()).ok()?;
            let item: IShellItem = dialog.GetResult().ok()?;
            let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = path.to_string().ok()?;
            let mut p = PathBuf::from(s.trim_end_matches('\0'));
            if p.extension().is_none() {
                p.set_extension("zip");
            }
            Some(p)
        })();
        CoUninitialize();
        done
    }
}

#[cfg(windows)]
fn downloads_item() -> Option<windows::Win32::UI::Shell::IShellItem> {
    use windows::Win32::UI::Shell::{KNOWN_FOLDER_FLAG, SHCreateItemFromParsingName, SHGetKnownFolderPath, FOLDERID_Downloads};
    unsafe {
        let folder = SHGetKnownFolderPath(&FOLDERID_Downloads, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let text = folder.to_string().ok()?;
        SHCreateItemFromParsingName(&windows::core::HSTRING::from(text.trim_end_matches('\0')), None).ok()
    }
}

#[cfg(not(windows))]
pub fn choose_dest(_default_name: &str) -> Option<PathBuf> {
    None
}

/// The port's real worker. One export at a time: a second click while one
/// runs is dropped (the page keeps the button busy anyway).
pub struct Worker {
    exe: PathBuf,
    internal: Sender<Internal>,
    wake: Wake,
    busy: Arc<AtomicBool>,
}

impl Worker {
    pub fn new(exe: PathBuf, internal: Sender<Internal>, wake: Wake) -> Worker {
        Worker { exe, internal, wake, busy: Arc::new(AtomicBool::new(false)) }
    }
}

impl DiagPort for Worker {
    fn export(&self, facts: Value) {
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let state = WorkerState {
            exe: self.exe.clone(),
            internal: self.internal.clone(),
            wake: self.wake.clone(),
            busy: self.busy.clone(),
        };
        std::thread::Builder::new()
            .name("diag-export".into())
            .spawn(move || {
                let done = export_once(&state.exe, facts);
                state.busy.store(false, Ordering::SeqCst);
                let _ = state.internal.send(Internal::Diag(done));
                (state.wake)();
            })
            .ok();
    }
}

struct WorkerState {
    exe: PathBuf,
    internal: Sender<Internal>,
    wake: Wake,
    busy: Arc<AtomicBool>,
}

/// One dialog, one export, one report.
fn export_once(exe: &Path, facts: Value) -> DiagDone {
    let l = match launcher(exe) {
        Ok(l) => l,
        Err(e) => return DiagDone { path: None, error: Some(e) },
    };
    let Some(dest) = choose_dest(&default_file_name(&local_stamp())) else {
        return DiagDone::default();
    };
    match run(&l, &dest, &facts) {
        Ok(p) => DiagDone { path: Some(p), error: None },
        Err(e) => DiagDone { path: None, error: Some(e) },
    }
}

/// The port for the real app (`ports_in`).
pub fn worker(exe: &Path, internal: Sender<Internal>, wake: Wake) -> Box<dyn DiagPort> {
    Box::new(Worker::new(exe.to_path_buf(), internal, wake))
}

#[cfg(test)]
mod tests;
