//! Microphone level for the listening rings: RMS in dBFS, -50..0 mapped
//! linearly to 0..1 (macOS `AudioLevel`), reported about 20 times a second.

use crate::contracts::AUDIO_RATE;

/// Samples per level report at 24 kHz: 50 ms, i.e. 20 Hz.
pub const LEVEL_WINDOW: usize = (AUDIO_RATE / 20) as usize;

/// Root mean square of PCM16 samples, 0..1 of full scale.
pub fn rms(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples
        .iter()
        .map(|&v| {
            let f = f64::from(v) / 32768.0;
            f * f
        })
        .sum();
    (sum / samples.len() as f64).sqrt()
}

/// An RMS value (0..1 of full scale) mapped to the 0..1 meter.
pub fn level_from_rms(r: f64) -> f32 {
    if r <= 0.0 || !r.is_finite() {
        return 0.0;
    }
    let db = 20.0 * r.log10();
    ((db + 50.0) / 50.0).clamp(0.0, 1.0) as f32
}

pub fn level(samples: &[i16]) -> f32 {
    level_from_rms(rms(samples))
}

/// Accumulates samples and yields one level per `window` samples.
pub struct LevelMeter {
    window: usize,
    sum: f64,
    n: usize,
}

impl Default for LevelMeter {
    fn default() -> Self {
        Self::new(LEVEL_WINDOW)
    }
}

impl LevelMeter {
    pub fn new(window: usize) -> Self {
        Self {
            window: window.max(1),
            sum: 0.0,
            n: 0,
        }
    }

    pub fn push(&mut self, samples: &[i16], mut emit: impl FnMut(f32)) {
        for &v in samples {
            let f = f64::from(v) / 32768.0;
            self.sum += f * f;
            self.n += 1;
            if self.n == self.window {
                emit(level_from_rms((self.sum / self.n as f64).sqrt()));
                self.sum = 0.0;
                self.n = 0;
            }
        }
    }

    pub fn reset(&mut self) {
        self.sum = 0.0;
        self.n = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(amp: f64, n: usize) -> Vec<i16> {
        (0..n)
            .map(|i| (amp * 32767.0 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 24000.0).sin()) as i16)
            .collect()
    }

    #[test]
    fn silence_is_zero() {
        assert_eq!(level(&[0; 1200]), 0.0);
        assert_eq!(level(&[]), 0.0);
    }

    #[test]
    fn full_scale_sine_is_about_094() {
        // A full-scale sine has RMS -3 dBFS: (50 - 3) / 50.
        let l = level(&sine(1.0, 2400));
        assert!((l - 0.94).abs() < 0.01, "{l}");
    }

    #[test]
    fn minus_50_dbfs_floor_and_minus_20() {
        // -20 dBFS RMS -> 0.6; below -50 dBFS -> 0.
        assert!((level_from_rms(0.1) - 0.6).abs() < 1e-6);
        assert_eq!(level_from_rms(10f64.powf(-60.0 / 20.0)), 0.0);
        assert_eq!(level_from_rms(2.0), 1.0);
    }

    #[test]
    fn meter_reports_20_times_a_second() {
        let mut m = LevelMeter::default();
        let mut n = 0;
        let s = sine(0.5, 24000);
        for piece in s.chunks(777) {
            m.push(piece, |_| n += 1);
        }
        assert_eq!(n, 20);
    }
}
