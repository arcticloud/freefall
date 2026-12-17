//! S4b: the DLLs freefall-windows.exe imports load from System32 only
//! (`/DEPENDENTLOADFLAG:0x800`, LOAD_LIBRARY_SEARCH_SYSTEM32), never from the
//! folder it runs in, and nothing in the sources loads a DLL by name with
//! the default search. Reads the built program's PE headers; runs nothing.
#![cfg(windows)]

use std::path::Path;

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// IMAGE_LOAD_CONFIG_DIRECTORY64.DependentLoadFlags of a PE32+ file, or None
/// when it has no load config that holds the field.
fn dependent_load_flags(path: &Path) -> Option<u16> {
    let b = std::fs::read(path).unwrap();
    let pe = u32_at(&b, 0x3C) as usize;
    assert_eq!(&b[pe..pe + 4], b"PE\0\0");
    let coff = pe + 4;
    let sections = u16_at(&b, coff + 2) as usize;
    let opt = coff + 20;
    let opt_size = u16_at(&b, coff + 16) as usize;
    assert_eq!(u16_at(&b, opt), 0x20B, "PE32+");
    // Data directory 10: the load configuration.
    let (rva, size) = (u32_at(&b, opt + 112 + 80), u32_at(&b, opt + 112 + 84));
    if rva == 0 || size < 0x50 {
        return None;
    }
    let table = opt + opt_size;
    for i in 0..sections {
        let s = table + i * 40;
        let (vsize, vaddr, raw) = (u32_at(&b, s + 8), u32_at(&b, s + 12), u32_at(&b, s + 20));
        if (vaddr..vaddr + vsize).contains(&rva) {
            let at = (rva - vaddr + raw) as usize;
            return Some(u16_at(&b, at + 0x4E));
        }
    }
    None
}

#[test]
fn freefall_windows_loads_its_dlls_from_system32_only() {
    let exe = Path::new(env!("CARGO_BIN_EXE_freefall-windows"));
    assert_eq!(dependent_load_flags(exe), Some(0x800), "{}", exe.display());
}

/// Every `.rs` file under `dir`.
fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_dll_is_loaded_by_name_from_the_default_search() {
    let clients = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for crate_dir in ["windows/src", "windows-app/src", "core/src"] {
        sources(&clients.join(crate_dir), &mut files);
    }
    assert!(files.len() > 20);
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        for bad in ["LoadLibraryW(", "LoadLibraryA(", "LOAD_LIBRARY_SEARCH_APPLICATION_DIR"] {
            assert!(!text.contains(bad), "{}: {bad}", f.display());
        }
    }
}
