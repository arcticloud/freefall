//! The update waiter is a copy of heffy.exe in a folder this user can
//! write (`%LOCALAPPDATA%\Heffy\updates`). A DLL planted next to it under
//! the name of one heffy.exe imports must not load: every DLL comes from
//! System32. The copies planted here are System32's own files, so a failure
//! loads nothing harmful; the test only looks at where each module came from.
#![cfg(windows)]

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "../../windows/tests/common/pe.rs"]
mod pe;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32EnumProcessModulesEx(
        process: *mut c_void,
        modules: *mut *mut c_void,
        cb: u32,
        needed: *mut u32,
        filter: u32,
    ) -> i32;
    fn K32GetModuleFileNameExW(process: *mut c_void, module: *mut c_void, name: *mut u16, size: u32) -> u32;
}

/// Every module loaded in `child`, as full paths.
fn modules(child: &std::process::Child) -> Vec<String> {
    let h = child.as_raw_handle();
    let mut mods = vec![std::ptr::null_mut::<c_void>(); 1024];
    let mut needed = 0u32;
    // SAFETY: the child's handle (full access) and sized buffers.
    unsafe {
        if K32EnumProcessModulesEx(h, mods.as_mut_ptr(), (mods.len() * 8) as u32, &mut needed, 0x3) == 0 {
            return Vec::new();
        }
        mods.truncate((needed as usize / 8).min(mods.len()));
        mods.iter()
            .filter_map(|&m| {
                let mut buf = [0u16; 1024];
                let n = K32GetModuleFileNameExW(h, m, buf.as_mut_ptr(), buf.len() as u32);
                (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
            })
            .collect()
    }
}

/// The DLLs Windows always loads from System32 itself (KnownDLLs).
fn known_dlls() -> Vec<String> {
    let out = Command::new("reg")
        .args([
            "query",
            r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\KnownDLLs",
        ])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .filter(|w| w.to_lowercase().ends_with(".dll"))
        .map(|w| w.to_lowercase())
        .collect()
}

#[test]
fn a_dll_planted_beside_the_waiter_is_never_loaded() {
    let exe = Path::new(env!("CARGO_BIN_EXE_heffy"));
    let system32 = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let known = known_dlls();
    let imported: Vec<String> = pe::imports(exe)
        .into_iter()
        .map(|d| d.to_lowercase())
        .filter(|d| !d.starts_with("api-ms-") && !d.starts_with("ext-ms-") && !known.contains(d))
        .filter(|d| system32.join(d).is_file())
        .collect();
    // Also loaded later, from System32 by name: msi.dll and userenv.dll.
    let planted: Vec<String> = imported
        .iter()
        .cloned()
        .chain(["msi.dll".to_string(), "userenv.dll".to_string()])
        .collect();
    assert!(
        !imported.is_empty(),
        "heffy.exe imports DLLs that are not KnownDLLs, so the test means something"
    );
    let dir = std::env::temp_dir().join(format!("heffy-plant-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let waiter = dir.join("heffy-handoff.exe");
    std::fs::copy(exe, &waiter).unwrap();
    for d in &planted {
        std::fs::copy(system32.join(d), dir.join(d)).unwrap();
    }
    let mut child = Command::new(&waiter)
        .args([
            "--finish-update",
            "--wait-pid",
            &std::process::id().to_string(),
            "--file",
            "Heffy-windows-x64.msi",
            "--version",
            "0.3.0",
            "--sha256",
            &"a".repeat(64),
            "--size",
            "1",
        ])
        .env_clear()
        .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
        .env("LOCALAPPDATA", dir.join("local"))
        .env("PATH", &dir)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the waiter starts (no elevation prompt for its name)");
    // It waits for this test's process (up to 30 s); look while it does.
    let until = Instant::now() + Duration::from_secs(10);
    let mut loaded = Vec::new();
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
        loaded = modules(&child);
        if loaded.len() > 5 {
            break;
        }
    }
    let alive = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    assert!(alive, "the waiter was still waiting");
    let lower: Vec<String> = loaded.iter().map(|m| m.to_lowercase()).collect();
    let here = dir.to_string_lossy().to_lowercase();
    let from_here: Vec<&String> = lower
        .iter()
        .filter(|m| m.starts_with(&here) && !m.ends_with("heffy-handoff.exe"))
        .collect();
    assert!(from_here.is_empty(), "loaded from the waiter's folder: {from_here:?}");
    let sys = system32.to_string_lossy().to_lowercase();
    assert!(
        imported
            .iter()
            .any(|d| lower.iter().any(|m| m == &format!("{sys}\\{d}"))),
        "the imported DLLs came from System32: {lower:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
