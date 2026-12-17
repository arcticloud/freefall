//! Password fields out of frames, the decisions (as the macOS client's
//! `SecureFieldMask`): the bounds of password fields are blacked out of
//! every frame before it is encoded; their values are never read.
//!
//! - **The focused field fails closed.** Every frame asks UI Automation for
//!   the focused element (of any app on the full screen, of the bound app in
//!   Private mode). A password field there is masked; when UI Automation
//!   cannot tell (an error, a timeout, an unreadable IsPassword) or the
//!   field has no usable bounds, the frame is held: not sent at all.
//! - **Other password fields are best effort.** A scan of the app in front
//!   (or the bound app) for IsPassword elements runs in the background at
//!   most every [`SCAN_EVERY_MS`]; frames use the last scan of the same app.
//!
//! Limits: apps that do not report their fields to UI Automation, custom
//! controls, and a field that moved since the last scan. `win::secure` asks
//! Windows; this module decides and paints.

use crate::frame::Bgra;

pub const HOLD_UNKNOWN: &str = "frame held: the focused element may be a password field and could not be checked";
pub const HOLD_NO_BOUNDS: &str = "frame held: the focused password field has no bounds";
pub const HOLD_NO_UIA: &str = "frame held: UI Automation is unavailable, so password fields cannot be hidden";

/// How often the background scan for other password fields may run.
pub const SCAN_EVERY_MS: u64 = 500;
/// A scan older than this is not used.
pub const SCAN_TTL_MS: u64 = 2000;
/// Pixels added around every masked field (rounding, focus rings).
pub const PAD: f64 = 2.0;
/// Bounds beyond this are not a field on any screen.
const MAX_COORD: f64 = 1.0e6;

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
/// the focus reads around the capture (before and after it), `known` the
/// last scan's fields of the same app.
pub fn verdict(checks: &[Focus], known: &[[f64; 4]]) -> Result<Vec<[f64; 4]>, &'static str> {
    let mut out = Vec::new();
    for f in checks {
        match f {
            Focus::Plain => {}
            Focus::Secure(r) => out.push(*r),
            Focus::NoBounds => return Err(HOLD_NO_BOUNDS),
            Focus::Unknown => return Err(HOLD_UNKNOWN),
        }
    }
    out.extend(known.iter().copied().filter(|r| usable(*r)));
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
        assert_eq!(verdict(&[Focus::Plain, Focus::Plain], &[]), Ok(vec![]));
        assert_eq!(
            verdict(&[Focus::Secure(field), Focus::Plain], &[other]),
            Ok(vec![field, other])
        );
        // Either read around the capture can hold it.
        assert_eq!(verdict(&[Focus::Plain, Focus::Unknown], &[other]), Err(HOLD_UNKNOWN));
        assert_eq!(verdict(&[Focus::NoBounds, Focus::Plain], &[]), Err(HOLD_NO_BOUNDS));
        // A scan's unusable rect is dropped, never painted wrong.
        assert_eq!(verdict(&[Focus::Plain], &[[f64::NAN; 4], other]), Ok(vec![other]));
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
