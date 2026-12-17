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
    /// Lines of the summary drawn on the pill.
    pub lines: usize,
    /// The whole summary is on the pill. When it is not, the pill says so
    /// (`note`), and the button where Yes would be opens the panel: the
    /// person approves only text they could read in full (S14b).
    pub fits: bool,
    pub note: Option<Rect>,
    pub divider: Rect,
    pub no: Rect,
    pub no_text: Rect,
    /// Yes, or "Open panel" when the summary does not fit.
    pub yes: Rect,
    pub yes_text: Rect,
}

pub const NO: &str = "No";
pub const YES: &str = "Yes";
pub const PANEL: &str = "Open panel";
/// Under a summary that does not fit the pill.
pub const NOT_ALL: &str = "Full text in the panel. Yes is there.";
/// Summary lines on the pill (S14b).
pub const CONFIRM_LINES: usize = 3;
/// More than any summary needs: the height that tells whether it fits.
const ALL_LINES: usize = 10_000;

/// Points around the confirmation pill where no drawing the model made is
/// shown while the question waits (S14d).
pub const PILL_CLEAR: f64 = 200.0;
/// The header of everything the model wrote that the overlay shows (a
/// `say` bubble, note and answer cards), so it never passes for the app's
/// own words (S14d).
pub const MODEL_MARK: &str = "AI model";

/// A drawing covering `item` (global px) is near the pill at `pill` (global
/// px) on a monitor of `s` px per pt.
pub fn near_pill(item: &Rect, pill: &Rect, s: f64) -> bool {
    item.intersects(&pill.inset(-PILL_CLEAR * s, -PILL_CLEAR * s))
}

/// Where the pill stands when no question names a place (between
/// questions): the primary monitor's middle.
pub const CONFIRM_DEFAULT: (f64, f64) = (0.5, 0.4);

/// Where the confirmation pill sits (S14a, U3-4): on the monitor where the
/// pointer was when the question came (the person is looking there), at a
/// random spot in that monitor's middle chosen once per question. Nothing
/// the model sends (a `point`, a click target, the companion's flight) moves
/// it, it never flips at an edge, and no page can know in advance where
/// Yes will be: a page that tells the person "click here" cannot put Yes
/// under that click. Not the top centre: that is a maximised browser's tab
/// strip and address bar, the strip a page can most plausibly ask a person
/// to click.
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
pub fn confirm_home(monitors: &[(Rect, f64)], place: Option<(Vec2, f64, f64)>) -> ConfirmHome {
    let usable = |(r, s): &(Rect, f64)| r.w > 0.0 && r.h > 0.0 && s.is_finite() && *s > 0.0;
    let (mon, s) = place
        .and_then(|(at, _, _)| monitors.iter().find(|m| m.0.contains(at) && usable(m)))
        .or_else(|| monitors.iter().find(|(r, _)| r.x == 0.0 && r.y == 0.0))
        .or_else(|| monitors.first())
        .copied()
        .filter(usable)
        .unwrap_or((Rect::new(0.0, 0.0, 1920.0, 1080.0), 1.0));
    let (fx, fy) = place.map_or(CONFIRM_DEFAULT, |(_, fx, fy)| (fx.clamp(0.0, 1.0), fy.clamp(0.0, 0.8)));
    let origin = Vec2::new(mon.x + fx * mon.w, mon.y + fy * mon.h);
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

/// Countdown ring, summary (up to `CONFIRM_LINES` lines), divider, No and
/// Yes, in points relative to the pill's home (`confirm_home`): centred
/// under it, kept on that monitor. A summary longer than that, or one that
/// is not the `whole` question (the panel shows more), keeps two lines and
/// the note that the full text and Yes are in the panel.
pub fn confirm_pill(m: &dyn Measure, summary: &str, whole: bool, bounds: &Rect) -> ConfirmPill {
    let max_w = size::CONFIRM_SUMMARY_MAX_W;
    let (_, line_h) = m.measure("Ag", Font::Label, max_w, 1);
    let (_, full_h) = m.measure(summary, Font::Label, max_w, ALL_LINES);
    let fits = whole && full_h <= line_h * CONFIRM_LINES as f64 + 0.5;
    let lines = if fits { CONFIRM_LINES } else { CONFIRM_LINES - 1 };
    let (sw, sh) = m.measure(summary, Font::Label, max_w, lines);
    let (sw, sh) = (sw.min(max_w), sh.min(line_h * lines as f64 + 0.5));
    let (nt_w, nt_h) = if fits { (0.0, 0.0) } else { m.measure(NOT_ALL, Font::Label, max_w, 1) };
    let text_w = sw.max(nt_w.min(max_w));
    let text_h = sh + if fits { 0.0 } else { 2.0 + nt_h };
    let h = size::CONFIRM_H.max(text_h + 16.0);
    let yes_word = if fits { YES } else { PANEL };
    let (nw, nh) = m.measure(NO, Font::Label, 200.0, 1);
    let (yw, yh) = m.measure(yes_word, Font::Label, 200.0, 1);
    let bw_no = (nw + 22.0).max(44.0);
    let bw_yes = (yw + 22.0).max(48.0);
    let w = 6.0 + 22.0 + 9.0 + text_w + 12.0 + 0.5 + 8.0 + bw_no + 6.0 + bw_yes + 6.0;
    let rect = clamp_x(Rect::new(-w / 2.0, 0.0, w, h), bounds);
    let cy = rect.y + h / 2.0;
    let mut x = rect.x + 6.0;
    let ring = Rect::new(x, cy - 11.0, 22.0, 22.0);
    x += 22.0 + 9.0;
    let top = cy - text_h / 2.0;
    let summary_r = Rect::new(x, top, sw, sh);
    let note = (!fits).then(|| Rect::new(x, top + sh + 2.0, nt_w.min(max_w), nt_h));
    x += text_w + 12.0;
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
        summary: summary_r,
        lines,
        fits,
        note,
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

/// Height of the `MODEL_MARK` line over a `say` bubble's text.
pub const MARK_H: f64 = 15.0;

/// Bubble beside the body: right of it, or left when it would run off the
/// monitor. Its tail tip sits 16 pt from the body centre. `marked`: the
/// model's words (a `say`), headed by `MODEL_MARK`; a transcript (the
/// person's own words) is not.
pub fn bubble(m: &dyn Measure, text: &str, bounds: &Rect, marked: bool) -> BubbleLayout {
    bubble_at(m, text, bounds, marked, 16.0)
}

/// [`bubble`] starting `left` points right of the body centre (or as far
/// left of it when it flips at the monitor's edge).
pub fn bubble_at(m: &dyn Measure, text: &str, bounds: &Rect, marked: bool, left: f64) -> BubbleLayout {
    let inner = size::BUBBLE_MAX_W - 24.0;
    let (tw, th) = m.measure(text, Font::Bubble, inner, size::BUBBLE_LINES);
    let mark = if marked { MARK_H } else { 0.0 };
    let tw = tw.min(inner) + 3.0; // room for the transcript caret
    let tw = if marked { tw.max(m.measure(MODEL_MARK, Font::Caption, inner, 1).0 + 13.0) } else { tw };
    let tail = size::BUBBLE_TAIL;
    let w = tw + 24.0 + tail;
    let h = th + 18.0 + mark;
    let flip = left + 8.0 + size::BUBBLE_MAX_W > bounds.right();
    let x = if flip { -left - w } else { left };
    let rect = clamp_y(Rect::new(x, -h / 2.0, w, h), bounds);
    let body = if flip {
        Rect::new(rect.x, rect.y, w - tail, h)
    } else {
        Rect::new(rect.x + tail, rect.y, w - tail, h)
    };
    let text = Rect::new(body.x + 12.0, body.y + 9.0 + mark, tw, th);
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

    /// S14a, U3-4: the pill's place is the question's random spot on the
    /// monitor the pointer was on. The companion, a model `point`, the
    /// pointer later on: none of them moves it.
    #[test]
    fn the_confirmation_pill_stands_where_the_question_put_it() {
        let desk = [
            (Rect::new(-2560.0, 0.0, 2560.0, 1440.0), 1.0),
            (Rect::new(0.0, 0.0, 2560.0, 1440.0), 1.5),
            (Rect::new(-1265.0, 1440.0, 1920.0, 1080.0), 1.0),
        ];
        // The pointer on the left monitor: the pill is there.
        let home = confirm_home(&desk, Some((Vec2::new(-100.0, 700.0), 0.5, 0.4)));
        assert_eq!(home.s, 1.0);
        assert_eq!(home.origin, Vec2::new(-1280.0, 576.0));
        let a = confirm_pill(&Fake, "Press Return in Mail", true, &home.bounds);
        let px = home.to_px(a.rect);
        assert!((px.center().x + 1280.0).abs() < 1e-9, "centred on the spot: {px:?}");
        // Not the top strip of the monitor (a browser's tabs and address bar).
        assert!(px.y >= 0.25 * 1440.0, "{px:?}");
        // A monitor list in another order changes nothing.
        let mut other = desk;
        other.swap(0, 2);
        assert_eq!(confirm_home(&other, Some((Vec2::new(-100.0, 700.0), 0.5, 0.4))), home);
        // Another spot for another question.
        assert_ne!(confirm_home(&desk, Some((Vec2::new(-100.0, 700.0), 0.3, 0.5))), home);
        // The pointer off every monitor: the primary one.
        assert_eq!(confirm_home(&desk, Some((Vec2::new(9e9, 9e9), 0.5, 0.4))).s, 1.5);
        // Never off the screen and never flipped at an edge.
        let narrow = [(Rect::new(0.0, 0.0, 800.0, 600.0), 1.0)];
        for fx in [0.0, 0.3, 0.7, 1.0] {
            let n = confirm_home(&narrow, Some((Vec2::new(1.0, 1.0), fx, 0.55)));
            let p = n.to_px(confirm_pill(&Fake, &"x".repeat(200), true, &n.bounds).rect);
            assert!(p.x >= 0.0 && p.right() <= 800.0 && p.y >= 0.0 && p.bottom() <= 600.0, "{p:?}");
        }
        // No monitors at all (between display changes): still a place.
        assert!(confirm_home(&[], None).origin.x.is_finite());
    }

    #[test]
    fn confirm_parts_in_order_and_hit_rects() {
        let c = confirm_pill(&Fake, "Press Return in Mail", true, &screen());
        assert_eq!(c.rect.h, 34.0);
        assert!(c.fits && c.note.is_none());
        assert!(c.ring.right() < c.summary.x);
        assert!(c.summary.right() < c.divider.x);
        assert!(c.divider.right() < c.no.x && c.no.right() < c.yes.x);
        assert!(c.yes.right() <= c.rect.right());
        let long = "x".repeat(200);
        let l = confirm_pill(&Fake, &long, true, &screen());
        assert!(l.summary.w <= size::CONFIRM_SUMMARY_MAX_W);
    }

    /// Round 2 seam (S14a x N4/S17): a question whose whole text only the
    /// panel shows offers the panel on the pill, never Yes, however short
    /// its summary.
    #[test]
    fn a_question_with_more_text_than_its_summary_sends_yes_to_the_panel() {
        let short = confirm_pill(&Fake, "type: 851 characters", false, &screen());
        assert!(!short.fits && short.note.is_some(), "{short:?}");
        assert_eq!(short.lines, 2);
        assert!(confirm_pill(&Fake, "type: 851 characters", true, &screen()).fits);
    }

    /// S14b: up to three lines on the pill; past that the pill says the
    /// full text is in the panel and offers no Yes.
    #[test]
    fn a_long_summary_wraps_and_a_longer_one_sends_yes_to_the_panel() {
        // 340 pt at 7 pt a character: 48 characters a line.
        let two = confirm_pill(&Fake, &"a".repeat(60), true, &screen());
        assert!(two.fits && two.summary.h == 32.0 && two.lines == 3, "{two:?}");
        assert!(two.rect.h >= two.summary.h + 16.0);
        let three = confirm_pill(&Fake, &"a".repeat(140), true, &screen());
        assert!(three.fits && three.summary.h == 48.0, "{three:?}");
        let four = confirm_pill(&Fake, &"a".repeat(150), true, &screen());
        assert!(!four.fits, "{four:?}");
        assert_eq!(four.lines, 2);
        assert_eq!(four.summary.h, 32.0);
        let note = four.note.expect("the note");
        assert!(note.y >= four.summary.bottom() && note.bottom() <= four.rect.bottom());
        // Every part inside the pill, the buttons after the text.
        for r in [four.ring, four.summary, note, four.no, four.yes] {
            assert!(r.x >= four.rect.x && r.right() <= four.rect.right() + 1e-9, "{r:?}");
            assert!(r.y >= four.rect.y && r.bottom() <= four.rect.bottom() + 1e-9, "{r:?}");
        }
        assert!(note.right() < four.divider.x && four.no.right() < four.yes.x);
    }

    #[test]
    fn bubble_flips_near_the_right_edge_and_wraps() {
        let b = bubble(&Fake, "Hello", &screen(), false);
        assert!(b.tail_left && b.rect.x == 16.0);
        let near = Rect::new(-1000.0, -500.0, 1100.0, 1000.0); // 100 pt to the right edge
        let f = bubble(&Fake, "Hello", &near, false);
        assert!(!f.tail_left && f.rect.right() == -16.0);
        let long = bubble(&Fake, &"word ".repeat(80), &screen(), false);
        assert!(long.body.w <= size::BUBBLE_MAX_W + 3.0);
        assert_eq!(long.text.h, 64.0, "four lines at most");
    }

    /// S14d: the model's words carry the model's mark; drawings near the
    /// waiting pill are hidden.
    #[test]
    fn a_say_bubble_is_marked_and_drawings_keep_clear_of_the_pill() {
        let plain = bubble(&Fake, "Hi", &screen(), false);
        let said = bubble(&Fake, "Hi", &screen(), true);
        assert_eq!(said.body.h, plain.body.h + MARK_H);
        assert!(said.text.y >= said.body.y + MARK_H);
        assert!(said.body.w >= MODEL_MARK.len() as f64 * 7.0, "the mark fits: {said:?}");
        let pill = Rect::new(1000.0, 96.0, 500.0, 51.0);
        assert!(near_pill(&Rect::new(1100.0, 200.0, 50.0, 20.0), &pill, 1.5), "just under the pill");
        assert!(near_pill(&Rect::new(700.0, 0.0, 30.0, 30.0), &pill, 1.5), "beside it");
        assert!(!near_pill(&Rect::new(1100.0, 900.0, 50.0, 20.0), &pill, 1.5), "far below");
    }
}
