//! Whether the last left click came from the mouse or from a program. The
//! panel's confirmation buttons live in WebView2, whose input arrives in
//! another process, so the page cannot tell a `SendInput` click (the
//! agent's own, in Drive mode) from a real one: `event.isTrusted` is true
//! for both. While a confirmation waits, a low-level mouse hook on the UI
//! thread records the injected flag of every left button event, and the
//! shell marks the page's answer `injected` when the click was posted.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, LLMHF_INJECTED, LLMHF_LOWER_IL_INJECTED, MSLLHOOKSTRUCT, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP,
};

static HOOK: AtomicIsize = AtomicIsize::new(0);
static DOWN_INJECTED: AtomicBool = AtomicBool::new(false);
static UP_INJECTED: AtomicBool = AtomicBool::new(false);
/// A left click happened since the hook went in.
static CLICKED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn proc_(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = wp.0 as u32;
        if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP {
            // SAFETY: for WH_MOUSE_LL, lParam points at an MSLLHOOKSTRUCT.
            let info = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
            let injected = info.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0;
            if msg == WM_LBUTTONDOWN {
                DOWN_INJECTED.store(injected, Ordering::SeqCst);
            } else {
                UP_INJECTED.store(injected, Ordering::SeqCst);
            }
            CLICKED.store(true, Ordering::SeqCst);
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// Hook the mouse while `on` (a confirmation waits); call on the UI thread,
/// whose message loop runs the hook.
pub fn watch(on: bool) {
    let hooked = HOOK.load(Ordering::SeqCst) != 0;
    if on == hooked {
        return;
    }
    if on {
        DOWN_INJECTED.store(false, Ordering::SeqCst);
        UP_INJECTED.store(false, Ordering::SeqCst);
        CLICKED.store(false, Ordering::SeqCst);
        // SAFETY: a global low-level hook owned by this thread, removed below.
        let module = unsafe { GetModuleHandleW(None) }.ok();
        match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(proc_), module.map(Into::into), 0) } {
            Ok(h) => HOOK.store(h.0 as isize, Ordering::SeqCst),
            Err(e) => eprintln!("freefall-app: mouse hook: {e}"),
        }
    } else {
        let h = HHOOK(HOOK.swap(0, Ordering::SeqCst) as *mut _);
        // SAFETY: the hook this thread set.
        let _ = unsafe { UnhookWindowsHookEx(h) };
    }
}

/// The page's answer counts only after a left click the hook saw, and only
/// when neither its press nor its release was posted by a program.
pub fn last_click_real() -> bool {
    HOOK.load(Ordering::SeqCst) != 0
        && CLICKED.load(Ordering::SeqCst)
        && !DOWN_INJECTED.load(Ordering::SeqCst)
        && !UP_INJECTED.load(Ordering::SeqCst)
}
