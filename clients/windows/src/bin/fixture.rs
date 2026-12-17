//! FixtureApp for Windows: the end-to-end test's target. A borderless window
//! (no title bar, so its accessibility tree holds only these controls) with
//! a Name field, a Password field holding a known secret, and a button.
//! It prints `ready pid=N` once shown, `pressed name=TEXT` on every press of
//! the button (and shows the press under it, so a model can see it
//! worked), and exits by itself after two minutes. Keys work as in a
//! dialog: Tab moves between the controls, Return presses Press me. `--at X Y` places it
//! (virtual-screen pixels, any monitor; 120,120 by default) and `--topmost`
//! keeps it above other windows.

#[cfg(not(windows))]
fn main() {
    eprintln!("freefall-fixture is a Win32 app; it runs on Windows only");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = app::run() {
        eprintln!("fixture: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod app {
    use std::io::Write;

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        BN_CLICKED, BS_PUSHBUTTON, CreateWindowExW, DefWindowProcW, DispatchMessageW, ES_AUTOHSCROLL, ES_PASSWORD,
        GetDlgItem, GetMessageW, GetWindowTextW, HMENU, IDC_ARROW, IsDialogMessageW, KillTimer, LoadCursorW, MSG,
        PostQuitMessage, RegisterClassW, SW_SHOW, SetTimer, SetWindowTextW, ShowWindow, TranslateMessage,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND, WM_DESTROY, WM_TIMER, WNDCLASSW, WS_BORDER, WS_CHILD, WS_EX_TOPMOST,
        WS_POPUP, WS_TABSTOP, WS_VISIBLE,
    };
    use windows::core::{PCWSTR, w};

    pub const NAME_ID: i32 = 1;
    pub const PASSWORD_ID: i32 = 2;
    pub const BUTTON_ID: i32 = 3;
    /// The line under the button that shows the last press.
    pub const STATUS_ID: i32 = 4;
    /// The fixture's secret: the test checks it never leaves the client.
    pub const SECRET: &str = "fixture-secret-7f3a";
    const LIFETIME_MS: u32 = 120_000;
    /// The dialog manager's "which is the default button" (WM_USER) and
    /// the mark that one is set.
    const DM_GETDEFID: u32 = 0x0400;
    const DC_HASDEFID: u32 = 0x534B;

    fn text(hwnd: HWND, id: i32) -> String {
        // SAFETY: a child of our own window; the buffer outlives the call.
        unsafe {
            let Ok(child) = GetDlgItem(Some(hwnd), id) else {
                return String::new();
            };
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(child, &mut buf);
            String::from_utf16_lossy(&buf[..n.max(0) as usize])
        }
    }

    extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_COMMAND
                if (wparam.0 & 0xFFFF) as i32 == BUTTON_ID && ((wparam.0 >> 16) & 0xFFFF) as u32 == BN_CLICKED =>
            {
                let name = text(hwnd, NAME_ID);
                println!("pressed name={name}");
                let _ = std::io::stdout().flush();
                // On screen too, as a real app answers a press: a model
                // checking its work sees that the press happened.
                let shown: Vec<u16> = format!("Pressed with name: {name}")
                    .encode_utf16()
                    .chain(Some(0))
                    .collect();
                // SAFETY: a child of our own window; the text outlives the call.
                unsafe {
                    if let Ok(status) = GetDlgItem(Some(hwnd), STATUS_ID) {
                        let _ = SetWindowTextW(status, PCWSTR(shown.as_ptr()));
                    }
                }
                LRESULT(0)
            }
            // The dialog manager asks for the default button on Return:
            // Press me, as a form's submit button.
            DM_GETDEFID => LRESULT(((DC_HASDEFID << 16) | BUTTON_ID as u32) as isize),
            WM_TIMER => {
                // SAFETY: our own window and timer.
                unsafe {
                    let _ = KillTimer(Some(hwnd), 1);
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: default handling for everything else.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn child(
        parent: HWND,
        class: PCWSTR,
        title: PCWSTR,
        style: u32,
        id: i32,
        rect: [i32; 4],
    ) -> windows::core::Result<HWND> {
        // SAFETY: a child window of our own top-level window.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                title,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                Some(parent),
                Some(HMENU(id as isize as *mut _)),
                None,
                None,
            )
        }
    }

    /// `--at X Y`: the window's top-left in virtual-screen pixels (any
    /// monitor, negative origins included); 120,120 by default. `--topmost`:
    /// above other windows, so a real click on it cannot land elsewhere.
    struct Options {
        at: (i32, i32),
        topmost: bool,
    }

    fn options(mut args: impl Iterator<Item = String>) -> Options {
        let mut o = Options {
            at: (120, 120),
            topmost: false,
        };
        while let Some(a) = args.next() {
            match a.as_str() {
                "--topmost" => o.topmost = true,
                "--at" => {
                    if let (Some(x), Some(y)) = (args.next(), args.next())
                        && let (Ok(x), Ok(y)) = (x.parse(), y.parse())
                    {
                        o.at = (x, y);
                    }
                }
                _ => {}
            }
        }
        o
    }

    pub fn run() -> windows::core::Result<()> {
        let Options { at: (x, y), topmost } = options(std::env::args().skip(1));
        // SAFETY: a plain Win32 window on this thread with its message loop.
        unsafe {
            // Physical pixels, as the client's: `--at` lands exactly where
            // asked on every monitor, whatever its scale.
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
            let instance = GetModuleHandleW(None)?;
            let class = w!("FreefallFixture");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                if topmost { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) },
                class,
                w!("Freefall Fixture"),
                WS_POPUP | WS_BORDER | WS_VISIBLE,
                x,
                y,
                440,
                200,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            child(hwnd, w!("STATIC"), w!("Name"), 0, 100, [12, 16, 80, 20])?;
            child(
                hwnd,
                w!("EDIT"),
                w!(""),
                (WS_BORDER | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32,
                NAME_ID,
                [100, 12, 300, 26],
            )?;
            child(hwnd, w!("STATIC"), w!("Password"), 0, 101, [12, 56, 80, 20])?;
            let secret: Vec<u16> = SECRET.encode_utf16().chain(Some(0)).collect();
            child(
                hwnd,
                w!("EDIT"),
                PCWSTR(secret.as_ptr()),
                (WS_BORDER | WS_TABSTOP).0 | (ES_PASSWORD | ES_AUTOHSCROLL) as u32,
                PASSWORD_ID,
                [100, 52, 300, 26],
            )?;
            child(
                hwnd,
                w!("BUTTON"),
                w!("Press me"),
                WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
                BUTTON_ID,
                [100, 110, 140, 34],
            )?;
            child(
                hwnd,
                w!("STATIC"),
                w!("Not pressed yet"),
                0,
                STATUS_ID,
                [100, 156, 330, 20],
            )?;
            let _ = ShowWindow(hwnd, SW_SHOW);
            SetTimer(Some(hwnd), 1, LIFETIME_MS, None);
            println!("ready pid={}", std::process::id());
            let _ = std::io::stdout().flush();
            let mut msg = MSG::default();
            // 0 is WM_QUIT and -1 an error: both end the loop (never spin on -1).
            while freefall_windows::hooks::pumped(GetMessageW(&mut msg, None, 0, 0).0)
                == freefall_windows::hooks::Pumped::Message
            {
                // Keys as in a dialog: Tab moves between the controls and
                // Return presses Press me (the default button).
                if IsDialogMessageW(hwnd, &msg).as_bool() {
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    }
}
