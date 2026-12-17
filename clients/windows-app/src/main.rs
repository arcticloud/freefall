//! `freefall-app`: Freefall for Windows as a desktop app. A tray icon, a
//! panel (WebView2), hold-to-talk voice, the companion overlay and the brain
//! it starts and keeps. The CLI client `freefall-windows` stays for scripts.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod audio;
mod autostart;
mod brainhost;
mod contracts;
mod controller;
mod history;
mod hotkeys;
mod keys;
mod overlay;
mod owner;
mod settings;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        // Cycles every overlay state on every monitor; Esc twice or 30 s ends it.
        Some("--overlay-demo") => overlay::demo(),
        // The panel with a canned AppView, no brain.
        Some("--ui-demo") => ui::demo(),
        // 3 s from the default microphone, prints chunk count and level.
        Some("--mic-test") => audio::mic_test(),
        _ => controller::run(&args),
    };
    if let Err(e) = result {
        ui::fatal(&e);
        std::process::exit(1);
    }
}
