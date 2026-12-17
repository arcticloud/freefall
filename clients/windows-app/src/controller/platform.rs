//! Small Win32 adapters the controller needs and no other module offers:
//! the pointer, the clipboard, DPI awareness, the console for headless
//! output, and the single-instance guard.

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use std::sync::mpsc::Sender;
    use std::sync::{Mutex, OnceLock};

    use freefall_client_core::protocol::Point;
    use windows::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, HWND_BROADCAST, MSG,
        PostMessageW, RegisterClassW, RegisterWindowMessageW, TranslateMessage, WINDOW_EX_STYLE, WNDCLASSW,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::{PCWSTR, w};

    use crate::contracts::UiAction;
    use crate::controller::ports::Wake;

    const CF_UNICODETEXT: u32 = 13;

    /// Every coordinate is a physical pixel (as the backends and overlay use).
    pub fn dpi_aware() {
        // SAFETY: a process-wide setting; fails harmlessly when already set.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    pub fn cursor() -> Option<Point> {
        let mut p = POINT::default();
        // SAFETY: writes into `p`.
        unsafe { GetCursorPos(&mut p) }.ok()?;
        Some(Point {
            x: f64::from(p.x),
            y: f64::from(p.y),
        })
    }

    pub fn copy_text(text: &str) -> Result<(), String> {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * 2;
        // SAFETY: standard clipboard sequence; the memory is handed to the
        // clipboard on success and freed by us otherwise.
        unsafe {
            OpenClipboard(None).map_err(|e| format!("clipboard: {e}"))?;
            let result = (|| -> Result<(), String> {
                EmptyClipboard().map_err(|e| e.to_string())?;
                let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|e| e.to_string())?;
                let dst = GlobalLock(mem) as *mut u16;
                if dst.is_null() {
                    let _ = GlobalFree(Some(mem));
                    return Err("clipboard: no memory".into());
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                let _ = GlobalUnlock(mem);
                if let Err(e) = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))) {
                    let _ = GlobalFree(Some(mem));
                    return Err(e.to_string());
                }
                Ok(())
            })();
            let _ = CloseClipboard();
            result
        }
    }

    /// Lets a GUI-subsystem process print to the console it was started from.
    pub fn attach_console() {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // SAFETY: fails harmlessly without a parent console.
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }

    // -------------------------------------------------------------- one instance

    type Listener = Option<(Sender<UiAction>, Wake)>;
    static OPEN: OnceLock<Mutex<Listener>> = OnceLock::new();
    static MSG_ID: OnceLock<u32> = OnceLock::new();

    fn open_message() -> u32 {
        // SAFETY: a constant string.
        *MSG_ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("FreefallApp.OpenPanel")) })
    }

    /// The process-wide guard. Held for the app's life (the handle closes
    /// with the process).
    pub struct Instance(#[allow(dead_code)] HANDLE);

    /// None: another Freefall runs; it was asked to open its panel.
    pub fn acquire() -> Option<Instance> {
        // SAFETY: a named mutex in this session's namespace.
        unsafe {
            let h = CreateMutexW(None, true, w!("Local\\FreefallApp")).ok();
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = PostMessageW(Some(HWND_BROADCAST), open_message(), WPARAM(0), LPARAM(0));
                return None;
            }
            Some(Instance(h.unwrap_or_default()))
        }
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == open_message()
            && let Some(m) = OPEN.get()
            && let Ok(g) = m.lock()
            && let Some((tx, wake)) = g.as_ref()
        {
            let _ = tx.send(UiAction::OpenPanel);
            wake();
            return LRESULT(0);
        }
        // SAFETY: default handling.
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    /// A hidden top-level window (broadcasts skip message-only windows) that
    /// turns a second launch into `OpenPanel`.
    pub fn listen(actions: Sender<UiAction>, wake: Wake) {
        let _ = OPEN.set(Mutex::new(Some((actions, wake))));
        let _ = std::thread::Builder::new().name("freefall-instance".into()).spawn(|| {
            // SAFETY: class and window live on this thread with its loop.
            unsafe {
                let module = GetModuleHandleW(None).unwrap_or_default();
                let class = w!("FreefallAppInstance");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(proc_),
                    hInstance: module.into(),
                    lpszClassName: class,
                    ..Default::default()
                };
                RegisterClassW(&wc);
                let _ = open_message();
                let Ok(_hwnd) = CreateWindowExW(
                    WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0),
                    class,
                    PCWSTR::null(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(module.into()),
                    None,
                ) else {
                    return;
                };
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });
    }
}

#[cfg(not(windows))]
mod other {
    use freefall_client_core::protocol::Point;
    pub fn dpi_aware() {}
    pub fn cursor() -> Option<Point> {
        None
    }
    pub fn copy_text(_: &str) -> Result<(), String> {
        Err("no clipboard here".into())
    }
    pub fn attach_console() {}
}
#[cfg(not(windows))]
pub use other::*;
