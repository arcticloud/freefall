//! `show numbers` on the overlay: a numbered badge beside each control of
//! the window in front, and, after `click N`, a ring around that control
//! while the confirmation pill asks. Pure state; `render.rs` draws it.
//!
//! The session decides where each badge goes (`controls::number`: beside
//! the control when there is room, never over another control or badge) and
//! when the numbers go (used, hidden, out of time, another window in front,
//! Stop). The overlay keeps its own deadline as well, so a lost message can
//! never leave numbers on the screen.

use super::anim::{Rect, Vec2};

/// The numbers fade out by themselves after this long (the session's
/// `controls::NUMBERS_LIFE` is the same).
pub const LIFE: f64 = 20.0;
/// The ring stays at most this long (the longest a confirmation waits).
pub const RING_LIFE: f64 = 90.0;
/// A ring whose question has not come by then goes: the pick did not get
/// that far (refused, the control changed, the gate said no).
pub const RING_WAIT: f64 = 5.0;
pub const FADE_IN: f64 = 0.18;
pub const FADE_OUT: f64 = 0.25;
/// Badge size in points (two digits and their padding).
pub const BADGE: (f64, f64) = (26.0, 20.0);

#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
    pub n: u32,
    /// The control, global px.
    pub rect: Rect,
    pub start: f64,
    /// The question this ring marks: the first one asked after the pick.
    pub asked: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    /// Number and badge centre (global px).
    pub badges: Vec<(u32, Vec2)>,
    pub shown: f64,
    pub ring: Option<Ring>,
}

impl Marks {
    pub fn show(&mut self, badges: Vec<(u32, Vec2)>, now: f64) {
        self.badges = badges.into_iter().filter(|(n, p)| *n > 0 && p.x.is_finite() && p.y.is_finite()).collect();
        self.shown = now;
        self.ring = None;
    }

    /// Number `n` was picked: the other badges go, a ring marks the control.
    pub fn pick(&mut self, n: u32, rect: Rect, now: f64) {
        self.badges.clear();
        let sane = [rect.x, rect.y, rect.w, rect.h].iter().all(|v| v.is_finite()) && rect.w > 0.0 && rect.h > 0.0;
        self.ring = sane.then_some(Ring {
            n,
            rect,
            start: now,
            asked: None,
        });
    }

    /// A question `id` came up. The first one after a pick is the pick's;
    /// any other question takes the ring away, so it never sits beside a
    /// question about another control.
    pub fn asked(&mut self, id: &str) {
        if let Some(r) = &mut self.ring {
            match &r.asked {
                None => r.asked = Some(id.to_string()),
                Some(mine) if mine == id => {}
                Some(_) => self.ring = None,
            }
        }
    }

    pub fn clear(&mut self) {
        self.badges.clear();
        self.ring = None;
    }

    /// Drops what is out of time.
    pub fn advance(&mut self, now: f64) {
        if !self.badges.is_empty() && now - self.shown >= LIFE + FADE_OUT {
            self.badges.clear();
        }
        if self
            .ring
            .as_ref()
            .is_some_and(|r| now - r.start >= RING_LIFE || (r.asked.is_none() && now - r.start >= RING_WAIT))
        {
            self.ring = None;
        }
    }

    /// The badges' opacity at `now`: a short fade in, and out at the end.
    pub fn badge_alpha(&self, now: f64) -> f64 {
        let age = now - self.shown;
        let k_in = (age / FADE_IN).clamp(0.0, 1.0);
        let k_out = (1.0 - (age - LIFE) / FADE_OUT).clamp(0.0, 1.0);
        k_in * k_out
    }

    /// The ring breathes while it waits for the answer: 0..1.
    pub fn ring_pulse(&self, now: f64) -> f64 {
        self.ring.as_ref().map_or(0.0, |r| 0.5 - 0.5 * ((now - r.start) * std::f64::consts::TAU / 1.6).cos())
    }

    pub fn any(&self) -> bool {
        !self.badges.is_empty() || self.ring.is_some()
    }

    pub fn animating(&self, now: f64) -> bool {
        self.ring.is_some() || (!self.badges.is_empty() && (now - self.shown < FADE_IN || now - self.shown >= LIFE))
    }

    /// When the badges start to fade, if they are shown.
    pub fn next_event(&self) -> Option<f64> {
        (!self.badges.is_empty()).then_some(self.shown + LIFE)
    }

    /// Whether anything is drawn on monitor `r` (px), badges `s` px per pt.
    pub fn draws_on(&self, r: &Rect, s: f64) -> bool {
        let (w, h) = (BADGE.0 * s, BADGE.1 * s);
        self.badges.iter().any(|(_, p)| Rect::new(p.x - w, p.y - h, 2.0 * w, 2.0 * h).intersects(r))
            || self.ring.as_ref().is_some_and(|g| g.rect.inset(-24.0 * s, -24.0 * s).intersects(r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_fade_in_stay_then_go_by_themselves() {
        let mut m = Marks::default();
        m.show(vec![(1, Vec2::new(10.0, 10.0)), (2, Vec2::new(f64::NAN, 1.0)), (0, Vec2::new(5.0, 5.0))], 100.0);
        assert_eq!(m.badges.len(), 1, "no NaN, no number 0");
        assert_eq!(m.badge_alpha(100.0), 0.0);
        assert_eq!(m.badge_alpha(100.0 + FADE_IN), 1.0);
        assert!(m.animating(100.05) && !m.animating(105.0));
        assert_eq!(m.next_event(), Some(100.0 + LIFE));
        m.advance(100.0 + LIFE);
        assert!(m.any() && m.animating(100.0 + LIFE), "fading");
        m.advance(100.0 + LIFE + FADE_OUT);
        assert!(!m.any());
    }

    #[test]
    fn a_pick_leaves_only_its_ring_until_answered_or_out_of_time() {
        let mut m = Marks::default();
        m.show(vec![(1, Vec2::new(10.0, 10.0)), (2, Vec2::new(40.0, 10.0))], 0.0);
        m.pick(2, Rect::new(30.0, 0.0, 60.0, 20.0), 1.0);
        assert!(m.badges.is_empty());
        assert_eq!(m.ring.as_ref().map(|r| r.n), Some(2));
        assert!(m.animating(2.0), "it breathes while it waits");
        m.advance(1.0 + RING_LIFE);
        assert!(!m.any());
        m.pick(3, Rect::new(0.0, 0.0, 0.0, 10.0), 5.0);
        assert!(m.ring.is_none(), "an empty rect draws nothing");
    }

    #[test]
    fn the_ring_marks_only_its_own_question() {
        // Review 7: a pick that never got its question, or a later question
        // about something else, must not keep the ring around a control.
        let mut m = Marks::default();
        m.pick(5, Rect::new(30.0, 0.0, 60.0, 20.0), 0.0);
        m.advance(RING_WAIT);
        assert!(m.ring.is_none(), "no question came: the pick stopped earlier");
        m.pick(5, Rect::new(30.0, 0.0, 60.0, 20.0), 10.0);
        m.asked("c1");
        m.advance(10.0 + RING_WAIT + 1.0);
        assert!(m.ring.is_some(), "its question waits");
        m.asked("c1");
        assert!(m.ring.is_some());
        m.asked("c2");
        assert!(m.ring.is_none(), "another question: the ring goes");
    }

    #[test]
    fn it_draws_only_on_the_monitor_that_shows_it() {
        let mut m = Marks::default();
        m.show(vec![(1, Vec2::new(100.0, 100.0))], 0.0);
        assert!(m.draws_on(&Rect::new(0.0, 0.0, 1920.0, 1080.0), 1.0));
        assert!(!m.draws_on(&Rect::new(1920.0, 0.0, 1920.0, 1080.0), 1.0));
    }
}
