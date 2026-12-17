//! Stall watchdog for the microphone (macOS `MicrophoneAudioWatch` plus
//! `AppState.micStopAfter`): warns once when no PCM arrived for 2 s, stops
//! after 12 s. Any PCM counts, silence included: only missing buffers are a
//! stall (a muted mic still delivers zeros, a wedged driver delivers nothing).
//! Pure and clock-injected (seconds as `f64`) so tests drive it without waiting.

pub const WARN_AFTER: f64 = 2.0;
pub const STOP_AFTER: f64 = WARN_AFTER + 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Healthy,
    /// First check past `warn_after`; reported once per stall.
    Warn {
        stalled_for: f64,
    },
    /// Still stalled, already warned.
    Stalled {
        stalled_for: f64,
    },
    /// Past `stop_after`: the caller ends capture.
    Stop {
        stalled_for: f64,
    },
}

#[derive(Clone, Debug)]
pub struct AudioWatch {
    warn_after: f64,
    stop_after: f64,
    started_at: Option<f64>,
    last_pcm: Option<f64>,
    warned: bool,
}

impl Default for AudioWatch {
    fn default() -> Self {
        Self::new(WARN_AFTER, STOP_AFTER)
    }
}

impl AudioWatch {
    pub fn new(warn_after: f64, stop_after: f64) -> Self {
        Self {
            warn_after,
            stop_after: stop_after.max(warn_after),
            started_at: None,
            last_pcm: None,
            warned: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.started_at.is_some()
    }

    pub fn start(&mut self, now: f64) {
        self.started_at = Some(now);
        self.last_pcm = None;
        self.warned = false;
    }

    pub fn stop(&mut self) {
        self.started_at = None;
        self.last_pcm = None;
        self.warned = false;
    }

    /// PCM arrived. True when this ends a stall that was warned about, so the
    /// caller clears the warning once.
    pub fn pcm(&mut self, now: f64) -> bool {
        if self.started_at.is_none() {
            return false;
        }
        self.last_pcm = Some(now);
        std::mem::replace(&mut self.warned, false)
    }

    pub fn check(&mut self, now: f64) -> Verdict {
        let Some(start) = self.started_at else {
            return Verdict::Healthy;
        };
        let stalled_for = now - self.last_pcm.unwrap_or(start);
        if stalled_for >= self.stop_after {
            return Verdict::Stop { stalled_for };
        }
        if stalled_for >= self.warn_after {
            if self.warned {
                return Verdict::Stalled { stalled_for };
            }
            self.warned = true;
            return Verdict::Warn { stalled_for };
        }
        Verdict::Healthy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_once_then_stops() {
        let mut w = AudioWatch::default();
        w.start(100.0);
        assert_eq!(w.check(101.9), Verdict::Healthy);
        assert!(matches!(w.check(102.0), Verdict::Warn { .. }));
        assert!(matches!(w.check(105.0), Verdict::Stalled { .. }));
        assert!(matches!(w.check(112.0), Verdict::Stop { .. }));
    }

    #[test]
    fn pcm_recovers_and_resets() {
        let mut w = AudioWatch::default();
        w.start(0.0);
        assert!(!w.pcm(0.5));
        assert_eq!(w.check(2.4), Verdict::Healthy);
        assert!(matches!(w.check(2.6), Verdict::Warn { .. }));
        assert!(w.pcm(3.0), "recovery is reported once");
        assert!(!w.pcm(3.1));
        assert_eq!(w.check(4.9), Verdict::Healthy);
        assert!(matches!(w.check(5.2), Verdict::Warn { .. }), "a new stall warns again");
    }

    #[test]
    fn inactive_is_healthy() {
        let mut w = AudioWatch::default();
        assert_eq!(w.check(1e9), Verdict::Healthy);
        assert!(!w.pcm(1.0));
        w.start(0.0);
        w.stop();
        assert_eq!(w.check(100.0), Verdict::Healthy);
    }
}
