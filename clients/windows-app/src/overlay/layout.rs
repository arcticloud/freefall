//! Where the pill, the confirmation pill and the bubble sit around the
//! companion (macOS `OverlayRootView`, `LabelPill`, `ConfirmPill`,
//! `SpeechBubble`). Points, relative to the body centre; the renderer scales
//! by the DPI of the monitor the companion is on. Text is measured by the
//! caller (DirectWrite live, a fake in tests).

use super::anim::{Rect, Vec2};
use super::theme::{Font, size};

pub trait Measure {
    /// Width and height (points) of `text` wrapped at `max_w`, at most `max_lines` lines.
    fn measure(&self, text: &str, font: Font, max_w: f64, max_lines: usize) -> (f64, f64);
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusPill {
    pub rect: Rect,
    pub dot: (f64, f64),
    pub text: Rect,
}

pub const PILL_CENTER_Y: f64 = 22.0 + 15.0;

/// Keep `r` inside `bounds` horizontally (8 pt margin) when it fits.
fn clamp_x(mut r: Rect, bounds: &Rect) -> Rect {
    let (lo, hi) = (bounds.x + 8.0, bounds.right() - 8.0);
    if r.w <= hi - lo {
        if r.x < lo {
            r.x = lo;
        } else if r.right() > hi {
            r.x = hi - r.w;
        }
    }
    r
}

fn clamp_y(mut r: Rect, bounds: &Rect) -> Rect {
    let (lo, hi) = (bounds.y + 8.0, bounds.bottom() - 8.0);
    if r.h <= hi - lo {
        if r.y < lo {
            r.y = lo;
        } else if r.bottom() > hi {
            r.y = hi - r.h;
        }
    }
    r
}

/// Capsule under the body: dot, word. `bounds` = the monitor, in the same
/// space (points from the body centre).
pub fn status_pill(m: &dyn Measure, text: &str, bounds: &Rect) -> StatusPill {
    let (tw, th) = m.measure(text, Font::Label, 260.0, 1);
    let w = 10.0 + 6.0 + 7.0 + tw + 12.0;
    let h = size::PILL_H;
    let rect = clamp_x(Rect::new(-w / 2.0, PILL_CENTER_Y - h / 2.0, w, h), bounds);
    let rect = if rect.bottom() > bounds.bottom() - 4.0 {
        rect.offset(0.0, -(2.0 * PILL_CENTER_Y))
    } else {
        rect
    };
    let cy = rect.y + h / 2.0;
    StatusPill {
        dot: (rect.x + 13.0, cy),
        text: Rect::new(rect.x + 23.0, cy - th / 2.0, tw, th),
        rect,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfirmPill {
    pub rect: Rect,
    pub ring: Rect,
    pub summary: Rect,
    pub divider: Rect,
    pub no: Rect,
    pub no_text: Rect,
    pub yes: Rect,
    pub yes_text: Rect,
}

pub const NO: &str = "No";
pub const YES: &str = "Yes";

/// Points from the top of the primary monitor to the top of the
/// confirmation pill.
pub const CONFIRM_TOP: f64 = 64.0;

/// Where the confirmation pill sits (S14a): centred near the top of the
/// primary monitor. Nothing the model sends (a `point`, a click target, the
/// companion's flight) and nothing the pointer does moves it, and it never
/// flips at a screen edge, so a page cannot compute where Yes will appear
/// from coordinates it chose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfirmHome {
    /// The pill's top centre, global px.
    pub origin: Vec2,
    /// Px per pt on that monitor.
    pub s: f64,
    /// That monitor in points relative to `origin`.
    pub bounds: Rect,
}

impl ConfirmHome {
    /// Global px rect of a rect laid out relative to `origin` (points).
    pub fn to_px(&self, r: Rect) -> Rect {
        Rect::new(
            self.origin.x + r.x * self.s,
            self.origin.y + r.y * self.s,
            r.w * self.s,
            r.h * self.s,
        )
    }
}

/// `monitors` = (px rect, px per pt). The primary monitor is the one whose
/// top-left corner is the origin of the virtual screen.
pub fn confirm_home(monitors: &[(Rect, f64)]) -> ConfirmHome {
    let (mon, s) = monitors
        .iter()
        .find(|(r, _)| r.x == 0.0 && r.y == 0.0)
        .or_else(|| monitors.first())
        .copied()
        .filter(|(r, s)| r.w > 0.0 && r.h > 0.0 && s.is_finite() && *s > 0.0)
        .unwrap_or((Rect::new(0.0, 0.0, 1920.0, 1080.0), 1.0));
    let origin = Vec2::new(mon.center().x, mon.y + CONFIRM_TOP * s);
    ConfirmHome {
        origin,
        s,
        bounds: Rect::new(
            (mon.x - origin.x) / s,
            (mon.y - origin.y) / s,
            mon.w / s,
            mon.h / s,
        ),
    }
}

/// Countdown ring, summary, divider, No and Yes, in points relative to the
/// pill's home (`confirm_home`): centred under it, kept on that monitor.
pub fn confirm_pill(m: &dyn Measure, summary: &str, bounds: &Rect) -> ConfirmPill {
    let h = size::CONFIRM_H;
    let (sw, sh) = m.measure(summary, Font::Label, size::CONFIRM_SUMMARY_MAX_W, 1);
    let sw = sw.min(size::CONFIRM_SUMMARY_MAX_W);
    let (nw, nh) = m.measure(NO, Font::Label, 200.0, 1);
    let (yw, yh) = m.measure(YES, Font::Label, 200.0, 1);
    let bw_no = (nw + 22.0).max(44.0);
    let bw_yes = (yw + 22.0).max(48.0);
    let w = 6.0 + 22.0 + 9.0 + sw + 12.0 + 0.5 + 8.0 + bw_no + 6.0 + bw_yes + 6.0;
    let rect = clamp_x(Rect::new(-w / 2.0, 0.0, w, h), bounds);
    let cy = rect.y + h / 2.0;
    let mut x = rect.x + 6.0;
    let ring = Rect::new(x, cy - 11.0, 22.0, 22.0);
    x += 22.0 + 9.0;
    let summary = Rect::new(x, cy - sh / 2.0, sw, sh);
    x += sw + 12.0;
    let divider = Rect::new(x, cy - 9.0, 0.5, 18.0);
    x += 0.5 + 8.0;
    let no = Rect::new(x, cy - 12.0, bw_no, 24.0);
    let no_text = Rect::new(no.center().x - nw / 2.0, cy - nh / 2.0, nw, nh);
    x += bw_no + 6.0;
    let yes = Rect::new(x, cy - 12.0, bw_yes, 24.0);
    let yes_text = Rect::new(yes.center().x - yw / 2.0, cy - yh / 2.0, yw, yh);
    ConfirmPill {
        rect,
        ring,
        summary,
        divider,
        no,
        no_text,
        yes,
        yes_text,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BubbleLayout {
    /// The whole shape including the tail.
    pub rect: Rect,
    /// The rounded body.
    pub body: Rect,
    pub text: Rect,
    pub tail_left: bool,
    /// Tail tip y.
    pub tail_y: f64,
}

/// Bubble beside the body: right of it, or left when it would run off the
/// monitor. Its tail tip sits 16 pt from the body centre.
pub fn bubble(m: &dyn Measure, text: &str, bounds: &Rect) -> BubbleLayout {
    let inner = size::BUBBLE_MAX_W - 24.0;
    let (tw, th) = m.measure(text, Font::Bubble, inner, size::BUBBLE_LINES);
    let tw = tw.min(inner) + 3.0; // room for the transcript caret
    let tail = size::BUBBLE_TAIL;
    let w = tw + 24.0 + tail;
    let h = th + 18.0;
    let flip = 24.0 + size::BUBBLE_MAX_W > bounds.right();
    let x = if flip { -16.0 - w } else { 16.0 };
    let rect = clamp_y(Rect::new(x, -h / 2.0, w, h), bounds);
    let body = if flip {
        Rect::new(rect.x, rect.y, w - tail, h)
    } else {
        Rect::new(rect.x + tail, rect.y, w - tail, h)
    };
    let text = Rect::new(body.x + 12.0, body.y + 9.0, tw, th);
    let tail_y = 0.0f64.clamp(body.y + 12.0, body.bottom() - 12.0);
    BubbleLayout {
        rect,
        body,
        text,
        tail_left: !flip,
        tail_y,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// 7 pt per character, 16 pt lines, wrapping at `max_w`.
    pub struct Fake;
    impl Measure for Fake {
        fn measure(&self, text: &str, _f: Font, max_w: f64, max_lines: usize) -> (f64, f64) {
            let w = text.chars().count() as f64 * 7.0;
            let lines = ((w / max_w).ceil() as usize).clamp(1, max_lines.max(1));
            (w.min(max_w), lines as f64 * 16.0)
        }
    }

    fn screen() -> Rect {
        Rect::new(-1000.0, -500.0, 2000.0, 1000.0)
    }

    #[test]
    fn status_pill_sits_under_the_body() {
        let p = status_pill(&Fake, "Thinking", &screen());
        assert_eq!(p.rect.h, 26.0);
        assert!((p.rect.center().x).abs() < 1e-9, "centred");
        assert!((p.rect.center().y - 37.0).abs() < 1e-9);
        assert!(p.text.x > p.dot.0 && p.text.right() < p.rect.right());
    }

    #[test]
    fn pills_stay_on_screen() {
        let edge = Rect::new(-20.0, -500.0, 2000.0, 1000.0); // body 20 pt from the left edge
        let p = status_pill(&Fake, "Waiting for you", &edge);
        assert!(p.rect.x >= -12.0 - 1e-9);
    }

    /// S14a: the pill's place depends on the monitors only. The companion
    /// near the bottom-right corner (where the old pill flipped under the
    /// pointer), a model `point`, the pointer: none of them is an input.
    #[test]
    fn the_confirmation_pill_has_one_fixed_place() {
        let desk = [
            (Rect::new(-2560.0, 0.0, 2560.0, 1440.0), 1.0),
            (Rect::new(0.0, 0.0, 2560.0, 1440.0), 1.5),
            (Rect::new(-1265.0, 1440.0, 1920.0, 1080.0), 1.0),
        ];
        let home = confirm_home(&desk);
        assert_eq!(home.s, 1.5, "the primary monitor, not the first listed");
        assert_eq!(home.origin, Vec2::new(1280.0, CONFIRM_TOP * 1.5));
        let a = confirm_pill(&Fake, "Press Return in Mail", &home.bounds);
        let px = home.to_px(a.rect);
        assert!((px.center().x - 1280.0).abs() < 1e-9, "centred: {px:?}");
        assert!((px.y - CONFIRM_TOP * 1.5).abs() < 1e-9, "near the top: {px:?}");
        // The same desk always gives the same place, and a monitor list in
        // another order changes nothing.
        let mut other = desk;
        other.swap(0, 2);
        assert_eq!(confirm_home(&other), home);
        // Never off the screen and never flipped at an edge.
        let narrow = [(Rect::new(0.0, 0.0, 800.0, 600.0), 1.0)];
        let n = confirm_home(&narrow);
        let p = n.to_px(confirm_pill(&Fake, &"x".repeat(200), &n.bounds).rect);
        assert!(p.x >= 0.0 && p.right() <= 800.0 && p.y >= 0.0, "{p:?}");
        // No monitors at all (between display changes): still a place.
        assert!(confirm_home(&[]).origin.x.is_finite());
    }

    #[test]
    fn confirm_parts_in_order_and_hit_rects() {
        let c = confirm_pill(&Fake, "Press Return in Mail", &screen());
        assert_eq!(c.rect.h, 34.0);
        assert!(c.ring.right() < c.summary.x);
        assert!(c.summary.right() < c.divider.x);
        assert!(c.divider.right() < c.no.x && c.no.right() < c.yes.x);
        assert!(c.yes.right() <= c.rect.right());
        let long = "x".repeat(200);
        let l = confirm_pill(&Fake, &long, &screen());
        assert!(l.summary.w <= size::CONFIRM_SUMMARY_MAX_W);
    }

    #[test]
    fn bubble_flips_near_the_right_edge_and_wraps() {
        let b = bubble(&Fake, "Hello", &screen());
        assert!(b.tail_left && b.rect.x == 16.0);
        let near = Rect::new(-1000.0, -500.0, 1100.0, 1000.0); // 100 pt to the right edge
        let f = bubble(&Fake, "Hello", &near);
        assert!(!f.tail_left && f.rect.right() == -16.0);
        let long = bubble(&Fake, &"word ".repeat(80), &screen());
        assert!(long.body.w <= size::BUBBLE_MAX_W + 3.0);
        assert_eq!(long.text.h, 64.0, "four lines at most");
    }
}
