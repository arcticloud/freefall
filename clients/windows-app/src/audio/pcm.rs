//! Small PCM16 helpers with no OS dependency.

use crate::contracts::AUDIO_RATE;

/// Little-endian PCM16 bytes to samples. A chunk boundary may split a sample
/// (the transport does not promise even lengths): the odd byte waits in `odd`.
pub fn split_pcm(odd: &mut Option<u8>, pcm: &[u8]) -> Vec<i16> {
    let mut bytes = pcm;
    let mut samples = Vec::with_capacity(pcm.len() / 2 + 1);
    if let Some(lo) = odd.take() {
        match bytes.split_first() {
            Some((&hi, rest)) => {
                samples.push(i16::from_le_bytes([lo, hi]));
                bytes = rest;
            }
            None => *odd = Some(lo),
        }
    }
    let mut it = bytes.chunks_exact(2);
    samples.extend(it.by_ref().map(|p| i16::from_le_bytes([p[0], p[1]])));
    if let [b] = it.remainder() {
        *odd = Some(*b);
    }
    samples
}

/// A 24 kHz sine with 10 ms fades (no clicks), `amplitude` 0..1 of full
/// scale. Used by `--mic-test` and the playback tests.
pub fn tone(freq: f64, seconds: f64, amplitude: f64) -> Vec<i16> {
    let n = (seconds * f64::from(AUDIO_RATE)) as usize;
    let fade = (0.01 * f64::from(AUDIO_RATE)) as usize;
    (0..n)
        .map(|i| {
            let env = (i.min(n - 1 - i) as f64 / fade as f64).min(1.0);
            let v = amplitude * env * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(AUDIO_RATE)).sin();
            (v * 32767.0) as i16
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_has_fades_and_level() {
        let t = tone(440.0, 0.5, 0.1);
        assert_eq!(t.len(), 12_000);
        assert_eq!(t[0], 0);
        assert_eq!(*t.last().unwrap(), 0);
        let peak = t.iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!((3200..=3277).contains(&peak), "{peak}");
    }

    #[test]
    fn odd_byte_carries_over() {
        let mut odd = None;
        assert_eq!(split_pcm(&mut odd, &[0x01, 0x00, 0x34]), vec![1]);
        assert_eq!(odd, Some(0x34));
        assert_eq!(split_pcm(&mut odd, &[]), Vec::<i16>::new());
        assert_eq!(odd, Some(0x34));
        assert_eq!(split_pcm(&mut odd, &[0x12, 7, 0]), vec![0x1234, 7]);
        assert_eq!(odd, None);
    }
}
