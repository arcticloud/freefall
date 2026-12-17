//! Motion maths: points, the companion's flight (macOS `Flight.swift`),
//! easing, the follow spring, polylines. Pure and unit tested. Positions are
//! virtual-screen physical pixels; `scale` converts points to pixels.

use super::theme::buddy;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

impl Vec2 {
    pub const fn new(x: f64, y: f64) -> Self {
        Vec2 { x, y }
    }
    pub fn add(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x + o.x, self.y + o.y)
    }
    pub fn sub(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x - o.x, self.y - o.y)
    }
    pub fn mul(self, k: f64) -> Vec2 {
        Vec2::new(self.x * k, self.y * k)
    }
    pub fn len(self) -> f64 {
        self.x.hypot(self.y)
    }
    pub fn dist(self, o: Vec2) -> f64 {
        self.sub(o).len()
    }
    pub fn lerp(self, o: Vec2, k: f64) -> Vec2 {
        Vec2::new(self.x + (o.x - self.x) * k, self.y + (o.y - self.y) * k)
    }
}

/// Axis-aligned rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    pub fn center(&self) -> Vec2 {
        Vec2::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn contains(&self, p: Vec2) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }
    pub fn inset(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w - 2.0 * dx, self.h - 2.0 * dy)
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    pub fn union(&self, o: &Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect::new(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }
    pub fn offset(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    pub fn bounds(pts: &[Vec2]) -> Rect {
        let Some(f) = pts.first() else { return Rect::default() };
        let (mut a, mut b) = (*f, *f);
        for p in pts {
            a.x = a.x.min(p.x);
            a.y = a.y.min(p.y);
            b.x = b.x.max(p.x);
            b.y = b.y.max(p.y);
        }
        Rect::new(a.x, a.y, b.x - a.x, b.y - a.y)
    }
}

pub fn ease_in_out_cubic(u: f64) -> f64 {
    if u < 0.5 {
        4.0 * u * u * u
    } else {
        1.0 - (-2.0 * u + 2.0).powi(3) / 2.0
    }
}

pub fn ease_out_cubic(u: f64) -> f64 {
    1.0 - (1.0 - u.clamp(0.0, 1.0)).powi(3)
}

/// Farther than any virtual screen reaches (32k px a side): a point beyond
/// it, or one that is not a number, comes from a bad command, not a screen.
pub const MAX_COORD: f64 = 1.0e6;

/// A point the companion can be at.
pub fn sane(p: Vec2) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.x.abs() <= MAX_COORD && p.y.abs() <= MAX_COORD
}

/// The companion's flight from S to T: a quadratic Bezier that always arcs up the
/// screen, eased in and out, tilting toward travel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    pub start: Vec2,
    pub control: Vec2,
    pub end: Vec2,
    pub duration: f64,
    pub start_time: f64,
}

/// Where the companion is during a flight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlightPose {
    pub point: Vec2,
    /// Degrees.
    pub tilt: f64,
    pub scale: f64,
}

impl Flight {
    /// `scale` = pixels per point at the start (distance and lift are in points).
    /// A start or target that is not [`sane`] is replaced by the other end
    /// (no flight), never carried into the pose as inf or NaN.
    pub fn plan(s: Vec2, t: Vec2, at: f64, scale: f64) -> Flight {
        let (s, t) = match (sane(s), sane(t)) {
            (true, true) => (s, t),
            (true, false) => (s, s),
            (false, true) => (t, t),
            (false, false) => (Vec2::new(0.0, 0.0), Vec2::new(0.0, 0.0)),
        };
        let scale = if scale.is_finite() { scale } else { 1.0 };
        let d_px = s.dist(t).max(0.001);
        let d_pt = d_px / scale.max(0.1);
        let mid = s.lerp(t, 0.5);
        let mut n = Vec2::new(-(t.y - s.y) / d_px, (t.x - s.x) / d_px);
        if n.y > 0.0 || (n.y == 0.0 && n.x > 0.0) {
            n = n.mul(-1.0);
        }
        let lift = buddy::arc_lift(d_pt) * scale;
        Flight {
            start: s,
            control: mid.add(n.mul(lift)),
            end: t,
            duration: buddy::flight_duration(d_pt),
            start_time: at,
        }
    }

    pub fn progress(&self, t: f64) -> f64 {
        ((t - self.start_time) / self.duration).clamp(0.0, 1.0)
    }
    pub fn finished(&self, t: f64) -> bool {
        t >= self.start_time + self.duration
    }
    pub fn end_time(&self) -> f64 {
        self.start_time + self.duration
    }
    pub fn point(&self, e: f64) -> Vec2 {
        let (a, b, c) = ((1.0 - e) * (1.0 - e), 2.0 * (1.0 - e) * e, e * e);
        Vec2::new(
            a * self.start.x + b * self.control.x + c * self.end.x,
            a * self.start.y + b * self.control.y + c * self.end.y,
        )
    }
    pub fn tangent(&self, e: f64) -> Vec2 {
        Vec2::new(
            2.0 * (1.0 - e) * (self.control.x - self.start.x) + 2.0 * e * (self.end.x - self.control.x),
            2.0 * (1.0 - e) * (self.control.y - self.start.y) + 2.0 * e * (self.end.y - self.control.y),
        )
    }
    pub fn pose(&self, t: f64) -> FlightPose {
        self.pose_heading(t, -135.0, buddy::MAX_TILT)
    }

    /// The pose of a companion whose hotspot points `heading` degrees at
    /// rest (screen: 0 right, -90 up): it turns toward travel, at most
    /// `max_tilt` degrees.
    pub fn pose_heading(&self, t: f64, heading: f64, max_tilt: f64) -> FlightPose {
        let u = self.progress(t);
        let e = ease_in_out_cubic(u);
        let tan = self.tangent(e);
        let mut angle = tan.y.atan2(tan.x).to_degrees() - heading;
        while angle > 180.0 {
            angle -= 360.0;
        }
        while angle < -180.0 {
            angle += 360.0;
        }
        let w = (std::f64::consts::PI * u).sin();
        // Turn in fast and out late, so it points along its path most of the way.
        let w_turn = w.sqrt();
        let tilt = (angle * w_turn).clamp(-max_tilt, max_tilt);
        FlightPose {
            point: self.point(e),
            tilt,
            scale: 1.0 + 0.12 * w,
        }
    }
    /// Trail behind the companion, newest first: (point, diameter pt, opacity).
    pub fn trail(&self, t: f64) -> Vec<(Vec2, f64, f64)> {
        let mut out = Vec::new();
        if self.finished(t) {
            return out;
        }
        let n = buddy::TRAIL_SAMPLES;
        for i in 1..=n {
            let ti = t - i as f64 * buddy::TRAIL_STEP;
            if ti <= self.start_time {
                break;
            }
            let k = (i - 1) as f64 / (n - 1) as f64;
            out.push((
                self.point(ease_in_out_cubic(self.progress(ti))),
                7.0 - 6.0 * k,
                0.45 * (1.0 - k),
            ));
        }
        out
    }
}

/// The follow spring (critically damped-ish, macOS `advance`): one step.
pub fn spring_step(pos: Vec2, vel: Vec2, target: Vec2, dt: f64) -> (Vec2, Vec2) {
    let k: f64 = 120.0;
    let damp = 2.0 * k.sqrt() * 0.72;
    let a = Vec2::new(
        k * (target.x - pos.x) - damp * vel.x,
        k * (target.y - pos.y) - damp * vel.y,
    );
    let v = vel.add(a.mul(dt));
    (pos.add(v.mul(dt)), v)
}

pub mod polyline {
    use super::Vec2;

    pub fn length(pts: &[Vec2]) -> f64 {
        pts.windows(2).map(|w| w[0].dist(w[1])).sum()
    }

    /// The point `fraction` (0..1) of the way along.
    pub fn point_at(pts: &[Vec2], fraction: f64) -> Option<Vec2> {
        let first = *pts.first()?;
        let total = length(pts);
        if total <= 0.0 {
            return Some(first);
        }
        let mut left = fraction.clamp(0.0, 1.0) * total;
        for w in pts.windows(2) {
            let d = w[0].dist(w[1]);
            if left <= d {
                let k = if d == 0.0 { 0.0 } else { left / d };
                return Some(w[0].lerp(w[1], k));
            }
            left -= d;
        }
        pts.last().copied()
    }

    /// The first `fraction` of the polyline (ends exactly at the cut).
    pub fn trim(pts: &[Vec2], fraction: f64) -> Vec<Vec2> {
        if fraction >= 1.0 || pts.len() < 2 {
            return pts.to_vec();
        }
        let total = length(pts);
        let mut left = fraction.max(0.0) * total;
        let mut out = vec![pts[0]];
        for w in pts.windows(2) {
            let d = w[0].dist(w[1]);
            if left <= d {
                let k = if d == 0.0 { 0.0 } else { left / d };
                out.push(w[0].lerp(w[1], k));
                return out;
            }
            out.push(w[1]);
            left -= d;
        }
        out
    }

    /// Seconds ink takes at `speed` pixels per second (0.2..6 s).
    pub fn duration(pts: &[Vec2], speed: f64) -> f64 {
        (length(pts) / speed.max(1.0)).clamp(0.2, 6.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_ends_and_midpoint() {
        assert_eq!(ease_in_out_cubic(0.0), 0.0);
        assert_eq!(ease_in_out_cubic(1.0), 1.0);
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-9);
        assert!(ease_in_out_cubic(0.25) < 0.25 && ease_in_out_cubic(0.75) > 0.75);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn flight_arcs_up_and_lands() {
        let f = Flight::plan(Vec2::new(0.0, 500.0), Vec2::new(800.0, 500.0), 10.0, 1.0);
        assert!(f.control.y < 500.0, "arc must go up the screen: {:?}", f.control);
        assert_eq!(f.pose(10.0).point, Vec2::new(0.0, 500.0));
        let end = f.pose(10.0 + f.duration).point;
        assert!(end.dist(Vec2::new(800.0, 500.0)) < 1e-9);
        assert!(f.finished(10.0 + f.duration));
        // Mid-flight it is above the straight line, a little bigger, tilt limited.
        let mid = f.pose(10.0 + f.duration / 2.0);
        assert!(mid.point.y < 500.0);
        assert!(mid.scale > 1.1);
        assert!(mid.tilt.abs() <= 40.0);
        // Flying left still arcs up.
        let g = Flight::plan(Vec2::new(800.0, 500.0), Vec2::new(0.0, 500.0), 0.0, 1.0);
        assert!(g.control.y < 500.0);
    }

    #[test]
    fn flight_duration_is_bounded_and_dpi_neutral() {
        let a = Flight::plan(Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0), 0.0, 1.0);
        assert!((a.duration - 0.55).abs() < 1e-9);
        let b = Flight::plan(Vec2::new(0.0, 0.0), Vec2::new(5000.0, 0.0), 0.0, 1.0);
        assert!((b.duration - 1.2).abs() < 1e-9);
        // The same distance in points at 200 % takes the same time.
        let c = Flight::plan(Vec2::new(0.0, 0.0), Vec2::new(720.0, 0.0), 0.0, 1.0);
        let d = Flight::plan(Vec2::new(0.0, 0.0), Vec2::new(1440.0, 0.0), 0.0, 2.0);
        assert!((c.duration - d.duration).abs() < 1e-9);
    }

    #[test]
    fn trail_shrinks_and_fades() {
        let f = Flight::plan(Vec2::new(0.0, 0.0), Vec2::new(600.0, 400.0), 0.0, 1.0);
        let tr = f.trail(0.5);
        assert_eq!(tr.len(), 12);
        assert!(tr[0].1 > tr[11].1 && tr[0].2 > tr[11].2);
        assert!(f.trail(f.duration + 0.1).is_empty());
    }

    #[test]
    fn spring_converges_without_big_overshoot() {
        let (mut p, mut v) = (Vec2::new(0.0, 0.0), Vec2::default());
        let target = Vec2::new(100.0, 50.0);
        let mut max_x: f64 = 0.0;
        for _ in 0..120 {
            (p, v) = spring_step(p, v, target, 1.0 / 60.0);
            max_x = max_x.max(p.x);
        }
        assert!(p.dist(target) < 0.5, "{p:?}");
        assert!(max_x < 106.0, "overshoot {max_x}");
    }

    #[test]
    fn polyline_walk_and_trim() {
        let pts = [Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0), Vec2::new(10.0, 10.0)];
        assert_eq!(polyline::length(&pts), 20.0);
        assert_eq!(polyline::point_at(&pts, 0.75), Some(Vec2::new(10.0, 5.0)));
        let t = polyline::trim(&pts, 0.25);
        assert_eq!(t, vec![Vec2::new(0.0, 0.0), Vec2::new(5.0, 0.0)]);
        assert_eq!(polyline::trim(&pts, 1.0).len(), 3);
        assert_eq!(polyline::duration(&pts, 700.0), 0.2);
    }

    #[test]
    fn rect_basics() {
        let r = Rect::new(10.0, 10.0, 20.0, 10.0);
        assert!(r.contains(Vec2::new(15.0, 15.0)));
        assert!(!r.contains(Vec2::new(30.0, 15.0)));
        assert!(r.intersects(&Rect::new(25.0, 15.0, 10.0, 10.0)));
        assert_eq!(
            Rect::bounds(&[Vec2::new(3.0, 4.0), Vec2::new(-1.0, 8.0)]),
            Rect::new(-1.0, 4.0, 4.0, 4.0)
        );
    }
}
