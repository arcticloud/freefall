//! One timeline of the sounds Heffy itself plays (issue #12): the wake
//! chime, spoken replies, the Live model's voice, a notification — whatever
//! is handed to the render device registers the span it will sound for.
//!
//! `wakesound::verdict` asks [`is_heffy_own_span`]: sound Heffy hears from
//! itself is not "this computer was playing sound". The spans live on the
//! same clock as the capture timestamps and the output meter readings
//! (`std::time::Instant`; WASAPI device positions arrive as raw QPC ticks
//! and are converted with [`qpc_to_100ns`] and [`DeviceClock`]). Spans are
//! dropped after 60 s. Pure logic, no Windows calls on the tested path.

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
    /// bounded.
    pub fn register(&self, start: Instant, duration: Duration) {
        let end = start
            .checked_add(duration)
            .and_then(|t| t.checked_add(DEVICE_TAIL))
            .unwrap_or_else(Instant::now);
        let mut s = lock(&self.spans);
        prune(&mut s, end);
        s.push(Span { start, end });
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
/// recorded here lines up with the output meter readings.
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
