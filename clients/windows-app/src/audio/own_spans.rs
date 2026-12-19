//! One timeline of the sounds Heffy itself plays (issue #12): the wake
//! chime, spoken replies, the Live model's voice, a notification — whatever
//! is handed to the render device registers the span it will sound for.
//!
//! `wakesound::verdict` asks [`is_heffy_own_span`]: sound Heffy hears from
//! itself is not "this computer was playing sound". The spans live on the
//! same clock as the capture timestamps and the output meter readings
//! (`std::time::Instant`; WASAPI device positions arrive on the 100 ns
//! scale and map through [`DeviceClock`], raw QPC ticks convert with
//! [`qpc_to_100ns`]). Spans are dropped after 60 s. Pure logic, no Windows
//! calls on the tested path.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A device still sounds a moment after the last sample is handed to it:
/// every span covers this tail after its samples (0.2.5's chime tail).
pub const DEVICE_TAIL: Duration = Duration::from_millis(150);
/// Spans are dropped this long after they ended.
pub const KEEP: Duration = Duration::from_secs(60);
/// A device clock position further from `now` than this (past or future)
/// is a driver telling stories; the span then starts about now instead.
pub const TRUSTED: Duration = Duration::from_secs(2);
/// WASAPI reports positions in units of 100 ns, whatever the QPC frequency.
pub const WASAPI_UNITS_PER_SEC: i128 = 10_000_000;

/// A span of sound Heffy itself plays: `[start, end]`, the end already
/// including [`DEVICE_TAIL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: Instant,
    end: Instant,
}

/// The registry of Heffy's own sounds. Thread-safe; the render device's
/// thread records, the controller's thread asks.
#[derive(Default)]
pub struct OwnSpans {
    spans: Mutex<Vec<Span>>,
}

impl OwnSpans {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one sound Heffy plays: `duration` of real playback samples
    /// starting at `start` (samples / sample rate), plus the device tail.
    /// Old spans are dropped here, so a stream that only records stays
    /// bounded. The keep window runs from the clock's now, not from the new
    /// span's end: a span scheduled for the future must not expire what
    /// sounded before it.
    pub fn register(&self, start: Instant, duration: Duration) {
        let end = span_end(start, duration);
        let mut s = lock(&self.spans);
        prune(&mut s, Instant::now());
        s.push(Span { start, end });
    }

    /// The device stopped (a flush reset or its teardown) and had reached
    /// `played_to`: the frames of `marks` (the spans this device registered)
    /// that it never played are cut out, the ones it did play keep the tail
    /// of what sounded. `played_to` None: the device position could not be
    /// read, so nothing is trimmed — an unplayed span never becomes silence
    /// (readings inside it degrade the verdict to unknown, not to silent).
    pub fn trim(&self, marks: &[(Instant, Instant)], played_to: Option<Instant>) {
        let Some(played_to) = played_to else { return };
        let limit = played_to.checked_add(DEVICE_TAIL);
        let mut s = lock(&self.spans);
        s.retain_mut(|sp| {
            if !marks.iter().any(|(a, b)| *a == sp.start && *b == sp.end) {
                return true; // another stream's span: not this device's to cut
            }
            if sp.start >= played_to {
                return false; // queued behind the position: never sounded
            }
            match limit {
                Some(l) if sp.end > l => sp.end = l, // cut into the tail
                _ => {}
            }
            true
        });
    }

    /// Does any sound Heffy plays itself overlap `[t_start, t_end]`?
    pub fn is_heffy_own_span(&self, t_start: Instant, t_end: Instant) -> bool {
        let mut s = lock(&self.spans);
        prune(&mut s, Instant::now());
        s.iter().any(|sp| t_start <= sp.end && t_end >= sp.start)
    }

    /// The spans still kept, as (start, end with the tail) — for tests.
    pub fn spans(&self) -> Vec<(Instant, Instant)> {
        let mut s = lock(&self.spans);
        prune(&mut s, Instant::now());
        s.iter().map(|sp| (sp.start, sp.end)).collect()
    }
}

fn lock(m: &Mutex<Vec<Span>>) -> std::sync::MutexGuard<'_, Vec<Span>> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn prune(spans: &mut Vec<Span>, now: Instant) {
    spans.retain(|sp| now.saturating_duration_since(sp.end) < KEEP);
}

/// A device position read may be unreliable (a stale or future clock).
/// Trust it only within [`TRUSTED`] of `now`.
pub fn trusted(t: Option<Instant>, now: Instant) -> Option<Instant> {
    let t = t?;
    if t > now {
        (t.duration_since(now) <= TRUSTED).then_some(t)
    } else {
        (now.duration_since(t) <= TRUSTED).then_some(t)
    }
}

/// The end of a registered span: the samples plus the device tail.
pub fn span_end(start: Instant, duration: Duration) -> Instant {
    start
        .checked_add(duration)
        .and_then(|t| t.checked_add(DEVICE_TAIL))
        .unwrap_or_else(Instant::now)
}

/// Cuts what a device that just stopped never played out of the global
/// timeline (see [`OwnSpans::trim`]).
pub fn trim(marks: &[(Instant, Instant)], played_to: Option<Instant>) {
    global().trim(marks, played_to)
}

/// The registry every sound Heffy plays records itself into.
static GLOBAL: OnceLock<Arc<OwnSpans>> = OnceLock::new();

/// The registry the real playback path uses.
pub fn global() -> Arc<OwnSpans> {
    GLOBAL.get_or_init(|| Arc::new(OwnSpans::new())).clone()
}

/// Records one sound Heffy plays in the global registry.
pub fn register(start: Instant, duration: Duration) {
    global().register(start, duration)
}

/// Asks the global registry: does any sound Heffy plays overlap the span?
pub fn is_heffy_own_span(t_start: Instant, t_end: Instant) -> bool {
    global().is_heffy_own_span(t_start, t_end)
}

/// The moment a batch the device just accepted starts sounding: the device
/// was still playing `queued` frames ahead of it when the batch was handed
/// over (`GetCurrentPadding` at the top of the write), so the batch begins
/// after those, at the device's own frame rate.
pub fn starts_after_queued(handover: Instant, queued: u32, rate: u32) -> Instant {
    handover + Duration::from_secs_f64(f64::from(queued) / f64::from(rate.max(1)))
}

/// Raw QPC ticks on the shared 100 ns scale. `QueryPerformanceFrequency`
/// counts raw ticks per second; WASAPI positions are 100 ns units, so the
/// conversion needs the real counter frequency and rounds to the nearest
/// unit (like `audio::capture`, which reads the same clock on the input
/// side).
pub fn qpc_to_100ns(raw_qpc: i64, freq: i64) -> Option<i64> {
    if freq <= 0 {
        return None;
    }
    let product = i128::from(raw_qpc) * WASAPI_UNITS_PER_SEC;
    let f = i128::from(freq);
    let mut q = product / f;
    let rem = product % f;
    if rem.abs() * 2 >= f {
        q += if product < 0 { -1 } else { 1 };
    }
    i64::try_from(q).ok()
}

/// The render device's clock on the shared `Instant` scale: a base pair
/// (an `Instant` and its 100 ns value) and the QPC frequency. This is the
/// same clock the capture side maps WASAPI positions onto, so a span
/// recorded here lines up with the output meter readings. WASAPI's
/// `IAudioClock::GetPosition` reports both its device position and its
/// timestamp in 100 ns units: [`DeviceClock::instant_at_100ns`] maps them
/// directly, without a second conversion through the QPC frequency.
#[derive(Debug, Clone, Copy)]
pub struct DeviceClock {
    base: Instant,
    base_100ns: i64,
    freq: i64,
}

impl DeviceClock {
    /// Reads the real QPC around an `Instant::now()` (Windows).
    #[cfg(windows)]
    pub fn new() -> Self {
        let mut freq = 0i64;
        let mut q1 = 0i64;
        let mut q2 = 0i64;
        let _ = unsafe { windows::Win32::System::Performance::QueryPerformanceFrequency(&mut freq) };
        let _ = unsafe { windows::Win32::System::Performance::QueryPerformanceCounter(&mut q1) };
        let base = Instant::now();
        let _ = unsafe { windows::Win32::System::Performance::QueryPerformanceCounter(&mut q2) };
        let raw = q1 / 2 + q2 / 2;
        Self::from_parts(base, qpc_to_100ns(raw, freq).unwrap_or(0), freq)
    }

    /// A clock from known parts (tests, or a device that reported its own
    /// clock).
    pub fn from_parts(base: Instant, base_100ns: i64, freq: i64) -> Self {
        Self { base, base_100ns, freq }
    }

    /// WASAPI 100 ns timestamp on this clock. An unknown frequency, an
    /// unknown base or a zero timestamp cannot be mapped: None.
    pub fn instant_at_100ns(&self, qpc_100ns: i64) -> Option<Instant> {
        if self.freq <= 0 || self.base_100ns <= 0 || qpc_100ns == 0 {
            return None;
        }
        let delta = i128::from(qpc_100ns) - i128::from(self.base_100ns);
        let ns = delta.checked_mul(100)?;
        if ns >= 0 {
            let dur = Duration::from_nanos(u64::try_from(ns).ok()?);
            self.base.checked_add(dur)
        } else {
            let dur = Duration::from_nanos(u64::try_from(-ns).ok()?);
            self.base.checked_sub(dur)
        }
    }

    /// Raw QPC ticks (what WASAPI's `GetPosition` reports) on this clock.
    pub fn instant_at_qpc(&self, raw_qpc: i64) -> Option<Instant> {
        self.instant_at_100ns(qpc_to_100ns(raw_qpc, self.freq)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// 0.2 s of 24 kHz mono samples, like the wake chime.
    fn chime_pcm() -> Vec<i16> {
        vec![0; 24_000 / 5]
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_span_covers_the_real_samples_and_the_device_tail() {
        let t0 = Instant::now();
        let pcm = chime_pcm();
        let len = Duration::from_secs_f64(pcm.len() as f64 / 24_000.0);
        assert_eq!(len, ms(200));
        let r = OwnSpans::new();
        r.register(t0, len);
        let (start, end) = r.spans()[0];
        assert_eq!((start, end), (t0, t0 + len + DEVICE_TAIL));
        // Sounding through the whole span, quiet before and after.
        for d in [0, 100, 199, 200, 300, 349] {
            assert!(r.is_heffy_own_span(t0 + ms(d), t0 + ms(d)), "at +{d} ms");
        }
        for d in [0, 100, 199, 200, 300, 349] {
            assert!(
                !r.is_heffy_own_span(t0.checked_sub(ms(d)).unwrap_or(t0), t0.checked_sub(ms(1)).unwrap_or(t0)),
                "before at +{d} ms"
            );
        }
        assert!(!r.is_heffy_own_span(t0 + ms(360), t0 + ms(360)), "after the tail");
        assert!(!r.is_heffy_own_span(t0 + ms(351), t0 + ms(360)));
        assert!(r.is_heffy_own_span(t0 + ms(350), t0 + ms(350)));
    }

    #[test]
    fn two_overlapping_own_sounds_cover_the_whole_union() {
        let t0 = Instant::now();
        let r = OwnSpans::new();
        r.register(t0, ms(300)); // [t0, t0+450ms]
        r.register(t0 + ms(200), ms(300)); // [t0+200, t0+650ms]
        for d in (0..=650).step_by(10) {
            assert!(r.is_heffy_own_span(t0 + ms(d), t0 + ms(d)), "at +{d} ms");
        }
        assert!(!r.is_heffy_own_span(t0 + ms(700), t0 + ms(700)));
    }

    #[test]
    fn adjacent_own_sounds_leave_no_gap_between_them() {
        let t0 = Instant::now();
        let r = OwnSpans::new();
        // A chime (210 ms) and a notification that starts the moment the
        // chime's tail is over.
        r.register(t0, ms(210)); // ends t0+360ms
        r.register(t0 + ms(360), ms(400));
        for d in [359, 360, 361, 500] {
            assert!(r.is_heffy_own_span(t0 + ms(d), t0 + ms(d)), "at +{d} ms");
        }
        assert!(!r.is_heffy_own_span(t0 + ms(911), t0 + ms(911)));
    }

    #[test]
    fn spans_are_dropped_sixty_seconds_after_they_end() {
        let t0 = Instant::now();
        let r = OwnSpans::new();
        let old = t0 - Duration::from_secs(61);
        r.register(old, ms(200));
        assert!(r.spans().is_empty(), "an ended span past the keep window is gone");
        assert!(!r.is_heffy_own_span(old, old + ms(200)));
        // 59 s after the end it is still kept.
        let fresh = t0 - Duration::from_secs(59) - ms(200);
        r.register(fresh, ms(200));
        assert_eq!(r.spans().len(), 1);
        assert!(r.is_heffy_own_span(fresh, fresh + ms(200)));
    }

    #[test]
    fn a_device_clock_far_from_now_is_not_trusted() {
        let now = Instant::now();
        assert_eq!(trusted(Some(now - ms(500)), now), Some(now - ms(500)));
        assert_eq!(trusted(Some(now + TRUSTED), now), Some(now + TRUSTED));
        assert_eq!(trusted(Some(now - TRUSTED - ms(1)), now), None);
        assert_eq!(trusted(Some(now + TRUSTED + ms(1)), now), None);
        assert_eq!(trusted(None, now), None);
    }

    #[test]
    fn the_render_device_position_maps_at_a_two_mhz_clock() {
        // WASAPI's GetPosition already reports its timestamp on the 100 ns
        // scale: no second conversion with the QPC frequency may be applied
        // (at 2 MHz it would misplace the span five times over).
        let base = Instant::now();
        let c = DeviceClock::from_parts(base, 1_000_000_000, 2_000_000);
        assert_eq!(c.instant_at_100ns(1_000_000_000), Some(base));
        assert_eq!(c.instant_at_100ns(1_002_000_000), Some(base + ms(200)));
        assert_eq!(c.instant_at_100ns(999_000_000), Some(base - ms(100)));
        assert_eq!(c.instant_at_100ns(0), None);
        // A trusted position, as the render path uses it.
        assert_eq!(trusted(c.instant_at_100ns(1_002_000_000), base), Some(base + ms(200)));
    }

    #[test]
    fn a_batch_queued_behind_other_frames_starts_after_them() {
        // The clock timestamps the sample the device is playing now; the
        // batch just written goes after the frames still queued ahead of it
        // (GetCurrentPadding), so its span starts there and its full length
        // plus the tail ends after every sample of it.
        let t0 = Instant::now();
        let rate = 48_000u32;
        let queued = 96u32; // 2 ms of a previous batch still to play
        // The new batch: 0.5 s of synthetic PCM at the device rate.
        let frames = (rate as u64 / 2) as u32;
        let dur = Duration::from_secs_f64(f64::from(frames) / f64::from(rate));
        assert_eq!(dur, ms(500));
        let start = starts_after_queued(t0, queued, rate);
        assert_eq!(start, t0 + ms(2));
        let r = OwnSpans::new();
        r.register(start, dur);
        let (s, e) = r.spans()[0];
        assert_eq!((s, e), (start, start + dur + DEVICE_TAIL), "the full tail is covered");
        // Sounding through the last sample and its tail, quiet after.
        assert!(r.is_heffy_own_span(start + dur - ms(1), start + dur - ms(1)));
        assert!(r.is_heffy_own_span(e, e));
        assert!(!r.is_heffy_own_span(e + ms(1), e + ms(1)));
    }

    #[test]
    fn a_device_that_stops_cuts_what_it_never_played() {
        let t0 = Instant::now();
        let r = OwnSpans::new();
        // One span played halfway, one queued behind it that never sounded.
        r.register(t0, ms(400)); // [t0, t0+550ms]
        r.register(t0 + ms(550), ms(400)); // [t0+550, t0+1.1s]
        let marks = r.spans();
        assert_eq!(marks.len(), 2);
        // The device stopped at t0+200 ms: the first span is cut into its
        // played part plus the tail, the second never sounded and is gone.
        r.trim(&marks, Some(t0 + ms(200)));
        assert_eq!(r.spans(), vec![(t0, t0 + ms(200) + DEVICE_TAIL)]);
        // A span that stopped exactly as it ended keeps its own tail.
        r.register(t0 + Duration::from_secs(2), ms(400));
        let marks2 = r.spans();
        let (s2, _) = marks2[1];
        r.trim(&marks2, Some(s2 + ms(400)));
        assert_eq!(r.spans()[1], (s2, s2 + ms(400) + DEVICE_TAIL));
        // A span from another stream is never this device's to cut.
        let other = OwnSpans::new();
        other.register(t0 + Duration::from_secs(5), ms(400));
        other.trim(&[], Some(t0 + Duration::from_secs(6)));
        assert_eq!(other.spans().len(), 1, "no marks: nothing is trimmed");
        // Without a readable position nothing is trimmed: an unplayed span
        // can only degrade a verdict to unknown, never certify silence.
        let with_pos = OwnSpans::new();
        with_pos.register(t0 + Duration::from_secs(7), ms(400));
        with_pos.trim(&with_pos.spans(), None);
        assert_eq!(with_pos.spans().len(), 1);
    }

    #[test]
    fn a_future_span_does_not_expire_what_came_before_it() {
        let t0 = Instant::now();
        let r = OwnSpans::new();
        // A sound that just ended ...
        r.register(t0, ms(10));
        assert_eq!(r.spans().len(), 1);
        // ... then a long one scheduled minutes ahead: pruning runs against
        // the clock's now, not against the future span's end.
        r.register(t0 + Duration::from_secs(240), Duration::from_secs(60));
        assert_eq!(r.spans().len(), 2, "the past span survives a future registration");
        assert!(r.is_heffy_own_span(t0 + ms(5), t0 + ms(5)));
    }

    #[test]
    fn qpc_ticks_convert_to_the_100_ns_scale_at_the_real_frequency() {
        // A QPC that counts 100 ns units directly (10 MHz): identity.
        assert_eq!(qpc_to_100ns(1_000_000, 10_000_000), Some(1_000_000));
        assert_eq!(qpc_to_100ns(-1_000_000, 10_000_000), Some(-1_000_000));
        // A QPC at 2 MHz: 400_000 ticks are 0.2 s = 2_000_000 units.
        assert_eq!(qpc_to_100ns(400_000, 2_000_000), Some(2_000_000));
        // Rounding to the nearest unit: 7 ticks at 3 MHz are 23.33 units.
        assert_eq!(qpc_to_100ns(7, 3_000_000), Some(23));
        assert_eq!(qpc_to_100ns(8, 3_000_000), Some(27));
        assert_eq!(qpc_to_100ns(1, 0), None);
        assert_eq!(qpc_to_100ns(1, -5), None);
    }

    #[test]
    fn the_device_clock_maps_positions_at_two_different_qpc_frequencies() {
        let base = Instant::now();
        // 10 MHz: one tick is one 100 ns unit; 1e6 ticks after the base are 0.1 s.
        let c10 = DeviceClock::from_parts(base, 100_000_000, 10_000_000);
        assert_eq!(c10.instant_at_qpc(100_000_000), Some(base));
        assert_eq!(c10.instant_at_qpc(101_000_000), Some(base + ms(100)));
        // 2 MHz: tick 100_000_000 is 500_000_000 units (50 s) there;
        // 200_000 more ticks are also 0.1 s.
        let c2 = DeviceClock::from_parts(base, 500_000_000, 2_000_000);
        assert_eq!(c2.instant_at_qpc(100_000_000), Some(base));
        assert_eq!(c2.instant_at_qpc(100_200_000), Some(base + ms(100)));
        // And the same through the 100 ns scale.
        assert_eq!(c10.instant_at_100ns(101_000_000), Some(base + ms(100)));
        assert_eq!(c2.instant_at_100ns(501_000_000), Some(base + ms(100)));
        // A position before the base maps back into the past.
        assert_eq!(c10.instant_at_qpc(99_000_000), Some(base - ms(100)));
        // Zero ticks, no frequency or no base cannot be mapped.
        assert_eq!(c10.instant_at_qpc(0), None);
        assert_eq!(c10.instant_at_100ns(0), None);
        assert_eq!(DeviceClock::from_parts(base, 0, 10_000_000).instant_at_qpc(1), None);
        assert_eq!(DeviceClock::from_parts(base, 10, 0).instant_at_qpc(1), None);
        assert_eq!(DeviceClock::from_parts(base, 10, -1).instant_at_qpc(1), None);
    }
}
