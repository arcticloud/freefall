//! Design tokens of the companion, ported from macOS
//! `app/Sources/FreefallClient/UI/Theme.swift`. Sizes are points (DIPs):
//! the renderer draws in DIPs at each monitor's own DPI.

use crate::contracts::BuddyState;

/// Straight (not premultiplied) sRGB colour, 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn hex(v: u32) -> Self {
        Self::hexa(v, 1.0)
    }
    pub const fn hexa(v: u32, a: f32) -> Self {
        Rgba {
            r: ((v >> 16) & 0xFF) as f32 / 255.0,
            g: ((v >> 8) & 0xFF) as f32 / 255.0,
            b: (v & 0xFF) as f32 / 255.0,
            a,
        }
    }
    pub const WHITE: Rgba = Rgba::hex(0xFFFFFF);
    pub const BLACK: Rgba = Rgba::hex(0x000000);
    pub fn alpha(self, a: f32) -> Self {
        Rgba { a: self.a * a, ..self }
    }
}

/// The palette for one appearance (Windows light or dark apps setting).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub canopy: Rgba,
    pub canopy_hi: Rgba,
    pub canopy_deep: Rgba,
    pub sky: Rgba,
    pub hold: Rgba,
    pub hold_deep: Rgba,
    pub cutaway: Rgba,
    pub landed: Rgba,
    pub ink: Rgba,
    pub ink2: Rgba,
    pub ink3: Rgba,
    pub hairline: Rgba,
    pub hairline_strong: Rgba,
    pub surface: Rgba,
    pub surface_sunken: Rgba,
    /// The pill and bubble fill. macOS lays a 0.72/0.78 tint over a blurred
    /// material; Windows has no backdrop blur for a layered overlay, so the
    /// tint is nearly opaque to keep text readable on any background.
    pub material: Rgba,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Palette {
                dark,
                canopy: Rgba::hex(0xFF7246),
                canopy_hi: Rgba::hex(0xFF9C73),
                canopy_deep: Rgba::hex(0xF0582B),
                sky: Rgba::hex(0x7EAFFF),
                hold: Rgba::hex(0xFFBB2E),
                hold_deep: Rgba::hex(0xE8A010),
                cutaway: Rgba::hex(0xFF5577),
                landed: Rgba::hex(0x38C98B),
                ink: Rgba::hex(0xF3F4F7),
                ink2: Rgba::hex(0xA4A9B5),
                ink3: Rgba::hex(0x6D7380),
                hairline: Rgba::hexa(0xFFFFFF, 0.09),
                hairline_strong: Rgba::hexa(0xFFFFFF, 0.16),
                surface: Rgba::hex(0x1D1F26),
                surface_sunken: Rgba::hex(0x15171C),
                material: Rgba::hexa(0x1E2028, 0.94),
            }
        } else {
            Palette {
                dark,
                canopy: Rgba::hex(0xFF6233),
                canopy_hi: Rgba::hex(0xFF8F61),
                canopy_deep: Rgba::hex(0xE34A1C),
                sky: Rgba::hex(0x5E9BFF),
                hold: Rgba::hex(0xF2A600),
                hold_deep: Rgba::hex(0xD48A00),
                cutaway: Rgba::hex(0xE3365A),
                landed: Rgba::hex(0x1FA971),
                ink: Rgba::hex(0x15171C),
                ink2: Rgba::hex(0x5A606C),
                ink3: Rgba::hex(0x8C919C),
                hairline: Rgba::hexa(0x15171C, 0.10),
                hairline_strong: Rgba::hexa(0x15171C, 0.16),
                surface: Rgba::hex(0xFFFFFF),
                surface_sunken: Rgba::hex(0xF2F3F5),
                material: Rgba::hexa(0xFFFFFF, 0.94),
            }
        }
    }

    /// Dot colour of the status pill per state (macOS `BuddyState.dot`).
    pub fn dot(&self, s: BuddyState) -> Rgba {
        match s {
            BuddyState::Waiting | BuddyState::Paused => self.hold,
            BuddyState::Error => self.cutaway,
            BuddyState::Done => self.landed,
            _ => self.canopy,
        }
    }

    /// Body gradient stops, top-left to bottom-right (macOS `Gradient.colors`).
    pub fn body(&self, s: BuddyState) -> [Rgba; 3] {
        match s {
            BuddyState::Waiting | BuddyState::Paused => [self.hold.alpha(0.85), self.hold, self.hold_deep],
            BuddyState::Error => [self.cutaway.alpha(0.85), self.cutaway, self.cutaway],
            _ => [self.canopy_hi, self.canopy, self.canopy_deep],
        }
    }

    /// Glow under the body: colour, blur radius, y offset (macOS `BuddyView.glow`).
    pub fn glow(&self, s: BuddyState) -> (Rgba, f32, f32) {
        match s {
            BuddyState::Waiting | BuddyState::Paused => (self.hold.alpha(0.45), 7.0, 4.0),
            BuddyState::Error => (self.cutaway.alpha(0.4), 6.0, 4.0),
            BuddyState::Working => (self.canopy.alpha(0.55), 10.0, 6.0),
            _ => (self.canopy.alpha(0.40), 6.0, 4.0),
        }
    }
}

/// The companion ("the Drop"): sizes in points.
pub mod buddy {
    /// The body box; the tip (hotspot) is at (3, 3), the disc centre at (16, 16).
    pub const SIZE: f64 = 28.0;
    pub const TIP: (f64, f64) = (3.0, 3.0);
    pub const TIP_TO_CENTER: (f64, f64) = (13.0, 13.0);
    /// Where the tip rests relative to the user's pointer.
    pub const REST_OFFSET: (f64, f64) = (24.0, 20.0);
    pub const BREATH_PERIOD: f64 = 3.6;
    pub const TRAIL_SAMPLES: usize = 12;
    pub const TRAIL_STEP: f64 = 0.022;
    pub const MAX_TILT: f64 = 40.0;
    /// Gap from the body centre to the pill.
    pub const PILL_GAP: f64 = 22.0;

    /// Seconds to fly `d` points (macOS `flightDuration`, normal speed).
    pub fn flight_duration(d: f64) -> f64 {
        (d / 900.0).clamp(0.55, 1.2)
    }
    /// How far the flight arcs up, points.
    pub fn arc_lift(d: f64) -> f64 {
        (d * 0.22).min(110.0)
    }
}

pub mod size {
    pub const BUBBLE_RADIUS: f64 = 14.0;
    pub const CARD_RADIUS: f64 = 10.0;
    pub const PILL_H: f64 = 26.0;
    pub const CONFIRM_H: f64 = 34.0;
    pub const BUBBLE_MAX_W: f64 = 240.0;
    pub const BUBBLE_TAIL: f64 = 8.0;
    pub const BUBBLE_LINES: usize = 4;
    /// Longest confirmation summary before it is cut with an ellipsis.
    pub const CONFIRM_SUMMARY_MAX_W: f64 = 340.0;
}

/// Fonts (DirectWrite): family, size in DIPs, weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    /// 12 semibold: pill word, confirm summary, buttons.
    Label,
    /// 13.5 medium: say / transcript bubble.
    Bubble,
    /// 11 semibold monospaced digits: the countdown number.
    Mono,
    /// 12.5 semibold: drawn labels.
    DrawLabel,
    /// 15 semibold: drawn `text`.
    DrawText,
    /// 12.5 regular: note cards.
    Card,
    /// 13 regular: answer body.
    Body,
    /// 15 semibold: answer heading.
    Heading,
    /// 13.5 semibold: answer sub-heading.
    Heading2,
    /// 11 medium: card header ("Freefall").
    Caption,
    /// 13 bold: step badge numbers.
    Badge,
    /// 9.5 heavy: the "F" mark.
    Mark,
    /// 11 regular monospaced: code in the answer card.
    Code,
}

impl Font {
    pub fn size(self) -> f32 {
        match self {
            Font::Label => 12.0,
            Font::Bubble | Font::Heading2 => 13.5,
            Font::Mono | Font::Code => 11.0,
            Font::DrawLabel | Font::Card => 12.5,
            Font::DrawText | Font::Heading => 15.0,
            Font::Body | Font::Badge => 13.0,
            Font::Caption => 11.0,
            Font::Mark => 9.5,
        }
    }
    /// DirectWrite weight (400 regular, 500 medium, 600 semibold, 700 bold, 800 heavy).
    pub fn weight(self) -> i32 {
        match self {
            Font::Card | Font::Body | Font::Code => 400,
            Font::Bubble | Font::Caption => 500,
            Font::Badge => 700,
            Font::Mark => 800,
            _ => 600,
        }
    }
    /// Monospaced family (code). The countdown digits use Segoe UI, whose
    /// figures are already tabular.
    pub fn mono(self) -> bool {
        self == Font::Code
    }
}
