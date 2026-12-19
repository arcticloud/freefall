//! Streaming sample-rate converter: polyphase Kaiser-windowed sinc.
//!
//! Used when WASAPI will not convert for us (the device refuses
//! `AUTOCONVERTPCM`, or a multi-channel array where we take channel 0), for
//! the voice when the render device needs its own rate, and for Windows TTS
//! (22.05/16 kHz) to 24 kHz. The low-pass sits at 92 % of the lower Nyquist
//! with ~80 dB stopband, so 48 -> 24 kHz does not fold 12-24 kHz content
//! (keyboard clicks, fans) back into the speech band, which a plain linear
//! interpolator does.
//!
//! Output sample `n` sits exactly at input time `n * in / out` (the filter is
//! centred, not causal), so there is no group delay to compensate; the cost is
//! `half` input samples of look-ahead (about 1 ms at 48 kHz).

use std::f64::consts::PI;

/// Zero crossings of the sinc on each side of the centre.
const ZERO_CROSSINGS: f64 = 24.0;
/// Cut-off as a fraction of the lower of the two Nyquist frequencies.
const ROLLOFF: f64 = 0.92;
/// Kaiser beta for about 80 dB stopband attenuation.
const KAISER_BETA: f64 = 7.857;
/// Most filter phases we tabulate. Exact for every common pair of rates
/// (44.1 -> 24 kHz needs 80); unusual ratios use the nearest of these phases.
const MAX_PHASES: usize = 1024;

pub struct Resampler {
    in_rate: u32,
    out_rate: u32,
    /// out/in = up/down after reducing by the gcd.
    up: usize,
    down: usize,
    phases: usize,
    half: usize,
    taps: usize,
    table: Vec<f32>,
    buf: Vec<f32>,
    /// Index in `buf` of floor(time of the next output).
    pos: usize,
    /// Fractional part of that time, in 1/`up` input samples.
    phase: usize,
    total_in: u64,
    total_out: u64,
    passthrough: bool,
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Modified Bessel function of the first kind, order 0 (series).
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..64 {
        term *= q / (k as f64 * k as f64);
        sum += term;
        if term < sum * 1e-12 {
            break;
        }
    }
    sum
}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Result<Self, String> {
        if in_rate == 0 || out_rate == 0 || in_rate > 1_536_000 || out_rate > 1_536_000 {
            return Err(format!("unsupported sample rates {in_rate} -> {out_rate} Hz"));
        }
        let g = gcd(u64::from(in_rate), u64::from(out_rate));
        let up = (u64::from(out_rate) / g) as usize;
        let down = (u64::from(in_rate) / g) as usize;
        let mut r = Self {
            in_rate,
            out_rate,
            up,
            down,
            phases: 1,
            half: 1,
            taps: 2,
            table: Vec::new(),
            buf: Vec::new(),
            pos: 0,
            phase: 0,
            total_in: 0,
            total_out: 0,
            passthrough: up == down,
        };
        if r.passthrough {
            return Ok(r);
        }
        // Cut-off in cycles per input sample.
        let fc = 0.5 * (f64::from(out_rate) / f64::from(in_rate)).min(1.0) * ROLLOFF;
        let width = ZERO_CROSSINGS / (2.0 * fc);
        let half = width.ceil() as usize;
        let taps = 2 * half;
        let phases = up.min(MAX_PHASES);
        let i0b = bessel_i0(KAISER_BETA);
        let mut table = vec![0f32; phases * taps];
        for p in 0..phases {
            let frac = p as f64 / phases as f64;
            let row = &mut table[p * taps..(p + 1) * taps];
            let mut sum = 0.0;
            let mut tmp = vec![0f64; taps];
            for (k, c) in tmp.iter_mut().enumerate() {
                // Distance from the output time to input sample base + k.
                let tau = frac + (half as f64 - 1.0) - k as f64;
                let x = tau / width;
                if x.abs() >= 1.0 {
                    continue;
                }
                let arg = 2.0 * fc * tau;
                let sinc = if arg.abs() < 1e-12 {
                    1.0
                } else {
                    (PI * arg).sin() / (PI * arg)
                };
                let w = bessel_i0(KAISER_BETA * (1.0 - x * x).sqrt()) / i0b;
                *c = 2.0 * fc * sinc * w;
                sum += *c;
            }
            // Unity DC gain for every phase (no level ripple between phases).
            for (dst, c) in row.iter_mut().zip(tmp) {
                *dst = (c / sum) as f32;
            }
        }
        r.phases = phases;
        r.half = half;
        r.taps = taps;
        r.table = table;
        r.reset();
        Ok(r)
    }

    pub fn in_rate(&self) -> u32 {
        self.in_rate
    }

    pub fn out_rate(&self) -> u32 {
        self.out_rate
    }

    pub fn is_passthrough(&self) -> bool {
        self.passthrough
    }

    /// Forgets history (after a flush or a device change).
    pub fn reset(&mut self) {
        self.buf.clear();
        if !self.passthrough {
            // History of zeros so the first output sits at input time 0.
            self.buf.resize(self.half - 1, 0.0);
            self.pos = self.half - 1;
        } else {
            self.pos = 0;
        }
        self.phase = 0;
        self.total_in = 0;
        self.total_out = 0;
    }

    /// Converts `input`, appending to `out` every output sample whose input
    /// window is complete.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.total_in += input.len() as u64;
        if self.passthrough {
            out.extend_from_slice(input);
            self.total_out += input.len() as u64;
            return;
        }
        self.buf.extend_from_slice(input);
        self.run(out, u64::MAX);
    }

    /// Ends the stream: emits the outputs still owed for the input so far
    /// (`ceil(n_in * out / in)` in total) and resets.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        if !self.passthrough {
            let owed = (self.total_in * self.up as u64).div_ceil(self.down as u64);
            if owed > self.total_out {
                self.buf.resize(self.buf.len() + self.half + 1, 0.0);
                self.run(out, owed);
            }
        }
        self.reset();
    }

    fn run(&mut self, out: &mut Vec<f32>, limit: u64) {
        let taps = self.taps;
        while self.pos + self.half < self.buf.len() && self.total_out < limit {
            let base = self.pos + 1 - self.half;
            let p = if self.phases == self.up {
                self.phase
            } else {
                self.phase * self.phases / self.up
            };
            let coeffs = &self.table[p * taps..(p + 1) * taps];
            let window = &self.buf[base..base + taps];
            let acc: f32 = coeffs.iter().zip(window).map(|(c, x)| c * x).sum();
            out.push(acc);
            self.total_out += 1;
            self.phase += self.down;
            self.pos += self.phase / self.up;
            self.phase %= self.up;
        }
        // Keep only the history the next output needs.
        let keep_from = (self.pos + 1).saturating_sub(self.half);
        if keep_from > 0 {
            let drop = keep_from.min(self.buf.len());
            self.buf.drain(..drop);
            self.pos -= drop;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f64, rate: u32, amp: f64, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (amp * (2.0 * PI * freq * i as f64 / f64::from(rate)).sin()) as f32)
            .collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    fn convert(input: &[f32], from: u32, to: u32) -> Vec<f32> {
        let mut r = Resampler::new(from, to).unwrap();
        let mut out = Vec::new();
        r.push(input, &mut out);
        r.finish(&mut out);
        out
    }

    /// Output must equal the same tone sampled at the output rate, in phase.
    fn assert_tone_preserved(from: u32, to: u32, freq: f64, tol: f64) {
        let n = from as usize; // 1 s
        let out = convert(&tone(freq, from, 0.5, n), from, to);
        let want = tone(freq, to, 0.5, out.len());
        let edge = 200;
        let max_err = out[edge..out.len() - edge]
            .iter()
            .zip(&want[edge..want.len() - edge])
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(f64::from(max_err) < tol, "{from}->{to} {freq} Hz: max error {max_err}");
    }

    #[test]
    fn downsample_48k_keeps_speech_band() {
        assert_tone_preserved(48_000, 24_000, 1_000.0, 1e-3);
        assert_tone_preserved(48_000, 24_000, 8_000.0, 5e-3);
    }

    #[test]
    fn downsample_44k1_keeps_speech_band() {
        assert_tone_preserved(44_100, 24_000, 1_000.0, 1e-3);
        assert_tone_preserved(44_100, 24_000, 7_000.0, 5e-3);
    }

    #[test]
    fn upsample_16k_and_22k05() {
        assert_tone_preserved(16_000, 24_000, 1_000.0, 1e-3);
        assert_tone_preserved(22_050, 24_000, 3_000.0, 2e-3);
        assert_tone_preserved(24_000, 48_000, 440.0, 1e-3);
    }

    #[test]
    fn anti_alias_rejects_above_output_nyquist() {
        // 15 kHz and 20 kHz at 48 kHz would fold to 9 and 4 kHz at 24 kHz.
        for f in [15_000.0, 20_000.0] {
            let out = convert(&tone(f, 48_000, 0.5, 48_000), 48_000, 24_000);
            let r = rms(&out[200..out.len() - 200]);
            let db = 20.0 * (r / (0.5 / 2f64.sqrt())).log10();
            assert!(db < -60.0, "{f} Hz leaks at {db:.1} dB");
        }
    }

    #[test]
    fn length_is_exact() {
        for (from, to, n) in [
            (48_000, 24_000, 48_001),
            (44_100, 24_000, 44_100),
            (16_000, 24_000, 1_234),
            (24_000, 24_000, 777),
        ] {
            let out = convert(&vec![0.1; n], from, to);
            let want = (n as u64 * u64::from(to)).div_ceil(u64::from(from)) as usize;
            assert_eq!(out.len(), want, "{from}->{to} n={n}");
        }
    }

    #[test]
    fn chunked_equals_one_shot() {
        let input = tone(1_234.0, 44_100, 0.7, 20_000);
        let whole = convert(&input, 44_100, 24_000);
        let mut r = Resampler::new(44_100, 24_000).unwrap();
        let mut out = Vec::new();
        let mut i = 0;
        let mut step = 1;
        while i < input.len() {
            let end = (i + step).min(input.len());
            r.push(&input[i..end], &mut out);
            i = end;
            step = step % 997 + 37;
        }
        r.finish(&mut out);
        assert_eq!(out.len(), whole.len());
        assert!(out.iter().zip(&whole).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn dc_gain_is_unity() {
        let out = convert(&vec![0.25; 48_000], 48_000, 24_000);
        assert!(out[100..out.len() - 100].iter().all(|v| (v - 0.25).abs() < 1e-4));
    }

    #[test]
    fn rejects_zero_rate() {
        assert!(Resampler::new(0, 24_000).is_err());
    }
}
