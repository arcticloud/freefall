//! freefall-windows.exe (and the test fixture) load the DLLs they import
//! from System32 only, never from the folder they run in (a copy in
//! Downloads next to a planted version.dll or dwmapi.dll):
//! LOAD_LIBRARY_SEARCH_SYSTEM32 (S4b), as heffy.exe does. `main` sets the
//! same for what loads later (`win::harden_process`).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}
