//! Password fields out of frames, the decisions (as the macOS client's
//! `SecureFieldMask`): the bounds of password fields are blacked out of
//! every frame before it is encoded; their values are never read.
//!
//! - **The focused field fails closed.** Every frame asks UI Automation for
//!   the focused element (of any app on the full screen; in Private mode
//!   when it is in the bound app's window, [`focus_counts`]). A password
//!   field there is masked; when UI Automation cannot tell (an error, a
//!   timeout, IsPassword unreadable or not supported by a control that can
//!   take text, [`is_password`]) or the field has no usable bounds, the
//!   frame is held: not sent at all.
//! - **Other password fields fail closed too (S9).** A background scan of
//!   every window the frame shows (every visible window of the captured
//!   monitor on the full screen, [`screen_windows`]; the bound app's windows
//!   in Private mode) looks for IsPassword elements at most every
//!   [`SCAN_EVERY_MS`]. A frame is sent only with a scan that is fresh, did
//!   not fail and saw every window of the frame where it is now
//!   ([`scan_verdict`]); otherwise it is held until the next scan.
//!
//! Limits: apps that do not report their fields to UI Automation, custom
//! controls, and content that scrolls inside a window that did not move
//! since the last scan (at most [`SCAN_TTL_MS`] old). `win::secure` asks
//! Windows; this module decides and paints.

use crate::frame::Bgra;

pub const HOLD_UNKNOWN: &str = "frame held: the focused element may be a password field and could not be checked";
pub const HOLD_NO_BOUNDS: &str = "frame held: the focused password field has no bounds";
pub const HOLD_NO_UIA: &str = "frame held: UI Automation is unavailable, so password fields cannot be hidden";
pub const HOLD_SCAN_PENDING: &str = "frame held: the windows in it have not been checked for password fields yet";
pub const HOLD_SCAN_FAILED: &str = "frame held: the windows in it could not be checked for password fields";

/// How often the background scan for other password fields may run.
pub const SCAN_EVERY_MS: u64 = 500;
/// A scan older than this is not used.
pub const SCAN_TTL_MS: u64 = 2000;
/// How long a frame waits for the scan of the windows it shows before it is
/// held (N1): the first frame after a pause has no fresh scan yet.
pub const SCAN_WAIT_MS: u64 = 1200;
/// Pixels added around every masked field (rounding, focus rings).
pub const PAD: f64 = 2.0;
/// Bounds beyond this are not a field on any screen.
const MAX_COORD: f64 = 1.0e6;
/// The most windows one scan covers: more on one monitor (after the covered
/// ones are left out) holds the frame rather than scanning part of it.
pub const MAX_SCAN_WINDOWS: usize = 48;
/// The longest one scan may take; past it the scan failed (and holds).
pub const SCAN_BUDGET_MS: u64 = 1500;

/// What UI Automation answered for IsPassword, asked with ignoreDefault
/// (`GetCurrentPropertyValueEx(UIA_IsPasswordPropertyId, TRUE)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordProp {
    Yes,
    No,
    /// The provider does not implement it: the plain read would say false.
    NotSupported,
    /// An error, a timeout, or a value that is not a boolean.
    Unreadable,
}

/// UI Automation control types that never take typed text: button,
/// calendar, check box, hyperlink, image, list item, menu, menu bar, menu
/// item, progress bar, radio button, scroll bar, slider, spinner, status
/// bar, tab, tab item, tool bar, tool tip, tree item, header item, split
/// button, thumb, title bar, separator.
const NEVER_TEXT: [i32; 25] = [
    50000, 50001, 50002, 50005, 50006, 50007, 50009, 50010, 50011, 50012, 50013, 50014, 50015, 50016, 50017, 50018,
    50019, 50021, 50022, 50024, 50035, 50031, 50027, 50037, 50038,
];

/// Whether the focused element is a password field: None when it cannot be
/// told. "Not supported" counts as not a password only for a control that
/// never takes text; an edit, document, pane, window, custom control or a
/// type it does not know may be a field drawn by the app itself (S9).
pub fn is_password(answer: PasswordProp, control_type: Option<i32>) -> Option<bool> {
    match answer {
        PasswordProp::Yes => Some(true),
        PasswordProp::No => Some(false),
        PasswordProp::NotSupported if control_type.is_some_and(|t| NEVER_TEXT.contains(&t)) => Some(false),
        PasswordProp::NotSupported | PasswordProp::Unreadable => None,
    }
}

/// Private mode: whether the focused element is in the bound app's frames.
/// `element_is_target`: its process is the target; `foreground_is_target`:
/// the owner of the foreground top-level window is (None: not readable).
/// WebView2 content (new Outlook, Teams) runs in msedgewebview2.exe inside
/// the target's window, so the element's process alone is not enough (S9a):
/// the focus is left out only when both are known to be another app.
pub fn focus_counts(element_is_target: Option<bool>, foreground_is_target: Option<bool>) -> bool {
    !(element_is_target == Some(false) && foreground_is_target == Some(false))
}

/// One window a frame shows: raw HWND and global bounds `[x, y, w, h]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanWindow {
    pub hwnd: isize,
    pub rect: [f64; 4],
}

/// A visible window that may be in a whole-screen frame, topmost first.
/// `covers`: opaque, so what lies wholly under it is not in the frame
/// (`winlist::RawWindow::covers`: never a layered, DirectComposition,
/// shaped or cloaked window, N3).
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub hwnd: isize,
    pub rect: [f64; 4],
    pub covers: bool,
}

fn intersects(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

fn inside(inner: [f64; 4], outer: [f64; 4]) -> bool {
    inner[0] >= outer[0]
        && inner[1] >= outer[1]
        && inner[0] + inner[2] <= outer[0] + outer[2]
        && inner[1] + inner[3] <= outer[1] + outer[3]
}

/// The windows a whole-screen frame of `region` shows (S9b): every
/// candidate that meets the region, topmost first, except one wholly inside
/// an opaque window above it. None when that is more than
/// [`MAX_SCAN_WINDOWS`]: the frame is then held, never partly scanned.
pub fn screen_windows(candidates: &[Candidate], region: [f64; 4]) -> Option<Vec<ScanWindow>> {
    let mut out: Vec<ScanWindow> = Vec::new();
    let mut above: Vec<[f64; 4]> = Vec::new();
    for c in candidates {
        if !usable(c.rect) || !intersects(c.rect, region) {
            continue;
        }
        if !above.iter().any(|a| inside(c.rect, *a)) {
            if out.len() == MAX_SCAN_WINDOWS {
                return None;
            }
            out.push(ScanWindow {
                hwnd: c.hwnd,
                rect: c.rect,
            });
        }
        if c.covers {
            above.push(c.rect);
        }
    }
    Some(out)
}

/// The last scan: the windows it was asked for (where they were then), the
/// password fields it found, whether it finished, and its age.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanResult {
    pub windows: Vec<ScanWindow>,
    pub fields: Vec<[f64; 4]>,
    pub ok: bool,
    pub age_ms: u64,
}

/// The scanned fields a frame showing `now` may use, or why it is held: no
/// scan yet, one older than [`SCAN_TTL_MS`], one that did not see a window
/// of the frame where it is now (an app came forward, a window opened or
/// moved), or one that failed.
pub fn scan_verdict(now: &[ScanWindow], last: Option<&ScanResult>) -> Result<Vec<[f64; 4]>, &'static str> {
    if now.is_empty() {
        return Ok(Vec::new());
    }
    let Some(last) = last else {
        return Err(HOLD_SCAN_PENDING);
    };
    if last.age_ms >= SCAN_TTL_MS || now.iter().any(|w| !last.windows.contains(w)) {
        return Err(HOLD_SCAN_PENDING);
    }
    if !last.ok {
        return Err(HOLD_SCAN_FAILED);
    }
    Ok(last.fields.clone())
}

/// What UI Automation says about the focused element.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Focus {
    /// Not a password field (or nothing in the frame has focus).
    Plain,
    /// A password field with these global bounds `[x, y, w, h]`.
    Secure([f64; 4]),
    /// A password field without usable bounds.
    NoBounds,
    /// It could not be checked.
    Unknown,
}

/// Bounds that can be painted: finite, non-empty, on a plausible screen.
pub fn usable(r: [f64; 4]) -> bool {
    r.iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD) && r[2] > 0.0 && r[3] > 0.0
}

/// The focused element, from what was read: `is_password` None when it
/// could not be read; `bounds` its bounding rectangle when read.
pub fn focus_of(is_password: Option<bool>, bounds: Option<[f64; 4]>) -> Focus {
    match is_password {
        None => Focus::Unknown,
        Some(false) => Focus::Plain,
        Some(true) => match bounds {
            Some(r) if usable(r) => Focus::Secure(r),
            _ => Focus::NoBounds,
        },
    }
}

/// The rectangles to black out of a frame, or why it is held. `checks` are
/// the focus reads around the capture (before and after it), `scanned` the
/// [`scan_verdict`] for the windows it shows.
pub fn verdict(checks: &[Focus], scanned: Result<Vec<[f64; 4]>, &'static str>) -> Result<Vec<[f64; 4]>, &'static str> {
    let mut out = Vec::new();
    for f in checks {
        match f {
            Focus::Plain => {}
            Focus::Secure(r) => out.push(*r),
            Focus::NoBounds => return Err(HOLD_NO_BOUNDS),
            Focus::Unknown => return Err(HOLD_UNKNOWN),
        }
    }
    out.extend(scanned?.into_iter().filter(|r| usable(*r)));
    Ok(out)
}

/// Paint each global rect (padded by [`PAD`]) black in `img`, whose
/// top-left pixel is at global `origin`, one image pixel per global pixel.
pub fn black_out(img: &mut Bgra, origin: [f64; 2], rects: &[[f64; 4]]) {
    let (w, h) = (img.width as i64, img.height as i64);
    for r in rects.iter().filter(|r| usable(**r)) {
        let x0 = ((r[0] - PAD - origin[0]).floor() as i64).clamp(0, w);
        let y0 = ((r[1] - PAD - origin[1]).floor() as i64).clamp(0, h);
        let x1 = ((r[0] + r[2] + PAD - origin[0]).ceil() as i64).clamp(0, w);
        let y1 = ((r[1] + r[3] + PAD - origin[1]).ceil() as i64).clamp(0, h);
        for y in y0..y1 {
            let row = (y * w) as usize * 4;
            for px in img.data[row + x0 as usize * 4..row + x1 as usize * 4].chunks_exact_mut(4) {
                px.copy_from_slice(&[0, 0, 0, 255]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_focused_password_field_is_masked_and_an_unknown_one_holds_the_frame() {
        let field = [100.0, 50.0, 200.0, 24.0];
        assert_eq!(focus_of(Some(false), None), Focus::Plain);
        assert_eq!(focus_of(Some(true), Some(field)), Focus::Secure(field));
        assert_eq!(focus_of(None, Some(field)), Focus::Unknown);
        for bad in [
            None,
            Some([0.0, 0.0, 0.0, 10.0]),
            Some([f64::NAN, 0.0, 10.0, 10.0]),
            Some([0.0, 0.0, f64::INFINITY, 10.0]),
            Some([1.0e9, 0.0, 10.0, 10.0]),
        ] {
            assert_eq!(focus_of(Some(true), bad), Focus::NoBounds, "{bad:?}");
        }
        let other = [10.0, 10.0, 50.0, 20.0];
        assert_eq!(verdict(&[Focus::Plain, Focus::Plain], Ok(vec![])), Ok(vec![]));
        assert_eq!(
            verdict(&[Focus::Secure(field), Focus::Plain], Ok(vec![other])),
            Ok(vec![field, other])
        );
        // Either read around the capture can hold it.
        assert_eq!(
            verdict(&[Focus::Plain, Focus::Unknown], Ok(vec![other])),
            Err(HOLD_UNKNOWN)
        );
        assert_eq!(
            verdict(&[Focus::NoBounds, Focus::Plain], Ok(vec![])),
            Err(HOLD_NO_BOUNDS)
        );
        // A scan's unusable rect is dropped, never painted wrong.
        assert_eq!(
            verdict(&[Focus::Plain], Ok(vec![[f64::NAN; 4], other])),
            Ok(vec![other])
        );
        // A scan that is missing, stale or failed holds the frame (S9).
        assert_eq!(verdict(&[Focus::Plain], Err(HOLD_SCAN_PENDING)), Err(HOLD_SCAN_PENDING));
        assert_eq!(
            verdict(&[Focus::Secure(field)], Err(HOLD_SCAN_FAILED)),
            Err(HOLD_SCAN_FAILED)
        );
    }

    /// S9: a provider that does not implement IsPassword answers "not
    /// supported" with ignoreDefault; that is not "not a password".
    #[test]
    fn not_supported_is_unknown_unless_the_control_cannot_take_text() {
        const BUTTON: i32 = 50000;
        const EDIT: i32 = 50004;
        const WINDOW: i32 = 50032;
        const CUSTOM: i32 = 50025;
        assert_eq!(is_password(PasswordProp::Yes, Some(BUTTON)), Some(true));
        assert_eq!(is_password(PasswordProp::No, Some(EDIT)), Some(false));
        assert_eq!(is_password(PasswordProp::NotSupported, Some(EDIT)), None);
        assert_eq!(
            is_password(PasswordProp::NotSupported, Some(WINDOW)),
            None,
            "custom-drawn field"
        );
        assert_eq!(is_password(PasswordProp::NotSupported, Some(CUSTOM)), None);
        assert_eq!(is_password(PasswordProp::NotSupported, None), None);
        assert_eq!(
            is_password(PasswordProp::NotSupported, Some(99999)),
            None,
            "a type we do not know"
        );
        assert_eq!(is_password(PasswordProp::NotSupported, Some(BUTTON)), Some(false));
        assert_eq!(is_password(PasswordProp::Unreadable, Some(BUTTON)), None);
        assert_eq!(
            focus_of(is_password(PasswordProp::NotSupported, Some(EDIT)), None),
            Focus::Unknown
        );
    }

    /// S9a: in Private mode the focus counts when it is in the target's
    /// window, also when the element's process is another one (WebView2
    /// content in msedgewebview2.exe inside new Outlook or Teams). It is
    /// left out only when both its process and the foreground window's
    /// owner are known to be other apps.
    #[test]
    fn private_focus_goes_by_the_foreground_window_owner() {
        assert!(focus_counts(Some(true), Some(true)));
        assert!(focus_counts(Some(false), Some(true)), "WebView2 inside the target");
        assert!(focus_counts(Some(true), Some(false)));
        assert!(focus_counts(None, Some(false)));
        assert!(focus_counts(Some(false), None));
        assert!(!focus_counts(Some(false), Some(false)), "another app in front");
    }

    fn w(hwnd: isize, rect: [f64; 4]) -> ScanWindow {
        ScanWindow { hwnd, rect }
    }

    /// S9, S9b: a frame uses a scan only when it is fresh, did not fail and
    /// covered every window the frame shows where it is now. The first frame
    /// after an app switch, a new window or a window that moved is held
    /// until its scan.
    #[test]
    fn a_frame_needs_a_fresh_successful_scan_of_every_window_in_it() {
        let a = w(1, [0.0, 0.0, 800.0, 600.0]);
        let b = w(2, [900.0, 0.0, 400.0, 300.0]);
        let field = [10.0, 10.0, 100.0, 20.0];
        let scan = |windows: Vec<ScanWindow>, ok: bool, age_ms: u64| ScanResult {
            windows,
            fields: vec![field],
            ok,
            age_ms,
        };
        let done = scan(vec![a.clone(), b.clone()], true, 100);
        assert_eq!(scan_verdict(&[a.clone(), b.clone()], Some(&done)), Ok(vec![field]));
        assert_eq!(
            scan_verdict(&[b.clone()], Some(&done)),
            Ok(vec![field]),
            "a window closed"
        );
        assert_eq!(scan_verdict(&[a.clone()], None), Err(HOLD_SCAN_PENDING), "no scan yet");
        assert_eq!(
            scan_verdict(&[a.clone(), w(3, [0.0; 4])], Some(&done)),
            Err(HOLD_SCAN_PENDING),
            "a window the scan did not see (another app came forward)"
        );
        let moved = w(1, [5.0, 0.0, 800.0, 600.0]);
        assert_eq!(
            scan_verdict(&[moved], Some(&done)),
            Err(HOLD_SCAN_PENDING),
            "moved since"
        );
        assert_eq!(
            scan_verdict(&[a.clone()], Some(&scan(vec![a.clone()], true, SCAN_TTL_MS))),
            Err(HOLD_SCAN_PENDING),
            "too old"
        );
        assert_eq!(
            scan_verdict(&[a.clone()], Some(&scan(vec![a.clone()], false, 10))),
            Err(HOLD_SCAN_FAILED)
        );
        // Nothing to show, nothing to scan.
        assert_eq!(scan_verdict(&[], None), Ok(vec![]));
    }

    /// S9b: on the whole screen every visible window of the captured monitor
    /// is scanned, topmost first; a window wholly under an opaque one above
    /// it is not in the frame and is skipped, and too many windows is a hold,
    /// never a partial scan.
    #[test]
    fn the_whole_screen_scans_every_window_of_the_monitor() {
        let monitor = [0.0, 0.0, 1920.0, 1080.0];
        let c = |hwnd: isize, rect: [f64; 4], covers: bool| Candidate { hwnd, rect, covers };
        let picked = screen_windows(
            &[
                c(1, [100.0, 100.0, 300.0, 200.0], true),    // a dialog in front
                c(2, [0.0, 0.0, 1920.0, 1040.0], true),      // a maximized app
                c(3, [50.0, 50.0, 600.0, 400.0], true),      // under the maximized one
                c(4, [2000.0, 0.0, 800.0, 600.0], true),     // on the other monitor
                c(5, [0.0, 1040.0, 1920.0, 40.0], true),     // the taskbar
                c(6, [-10.0, -10.0, 1940.0, 1100.0], false), // a see-through window
            ],
            monitor,
        )
        .unwrap();
        let hwnds: Vec<isize> = picked.iter().map(|w| w.hwnd).collect();
        assert_eq!(hwnds, [1, 2, 5, 6]);
        // A see-through window (a layered overlay over the whole monitor,
        // N3) covers nothing: everything under it is scanned.
        let under_glass = screen_windows(
            &[
                c(1, [0.0, 0.0, 1920.0, 1080.0], false),
                c(2, [10.0, 10.0, 100.0, 100.0], true),
            ],
            monitor,
        )
        .unwrap();
        assert_eq!(under_glass.len(), 2);
        let many: Vec<Candidate> = (0..(MAX_SCAN_WINDOWS as isize + 1))
            .map(|i| c(i + 1, [i as f64 * 10.0, 0.0, 5.0, 5.0], true))
            .collect();
        assert_eq!(screen_windows(&many, monitor), None);
        assert_eq!(
            screen_windows(&many[..MAX_SCAN_WINDOWS], monitor).unwrap().len(),
            MAX_SCAN_WINDOWS
        );
    }

    #[test]
    fn black_out_paints_the_padded_rect_in_frame_pixels_only() {
        let mut img = Bgra::black(40, 30);
        for px in img.data.chunks_exact_mut(4) {
            px.copy_from_slice(&[200, 200, 200, 255]);
        }
        // The frame starts at global (1000, 500); the field is at (1010, 510) 5x4.
        black_out(&mut img, [1000.0, 500.0], &[[1010.0, 510.0, 5.0, 4.0]]);
        let at = |img: &Bgra, x: u32, y: u32| img.data[((y * 40 + x) * 4) as usize];
        for y in 8..16 {
            for x in 8..17 {
                assert_eq!(at(&img, x, y), 0, "({x},{y}) inside the padded field");
            }
        }
        assert_eq!(at(&img, 7, 10), 200);
        assert_eq!(at(&img, 17, 10), 200);
        assert_eq!(at(&img, 10, 7), 200);
        assert_eq!(at(&img, 10, 16), 200);
        // Partly off the frame, wholly off it, and hostile values: no panic.
        black_out(&mut img, [1000.0, 500.0], &[[990.0, 490.0, 15.0, 15.0]]);
        assert_eq!(at(&img, 0, 0), 0);
        black_out(
            &mut img,
            [1000.0, 500.0],
            &[[5000.0, 5000.0, 10.0, 10.0], [f64::NAN, 0.0, 1.0, 1.0], [0.0, 0.0, -5.0, 3.0]],
        );
        assert_eq!(img.data.len(), 40 * 30 * 4);
    }
}
