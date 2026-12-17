//! Format handling that does not need Windows: `WAVEFORMATEX(TENSIBLE)`
//! parsing, interleaved device samples -> 24 kHz mono PCM16, WAV parsing for
//! the TTS stream, and plain-words texts for audio HRESULTs.

use super::resample::Resampler;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleKind {
    U8,
    I16,
    /// Packed 3-byte samples.
    I24,
    /// 32-bit container; 24-bit-in-32 is MSB-aligned on Windows, so it scales
    /// the same as full 32-bit.
    I32,
    F32,
}

impl SampleKind {
    pub fn bytes(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::I16 => 2,
            Self::I24 => 3,
            Self::I32 | Self::F32 => 4,
        }
    }
}

/// A device or WAV stream format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    pub channels: u16,
    pub kind: SampleKind,
    /// Bytes per frame (all channels).
    pub block_align: u16,
}

impl Format {
    /// The brain's format: 24 kHz mono PCM16.
    pub const BRAIN: Format = Format {
        rate: 24_000,
        channels: 1,
        kind: SampleKind::I16,
        block_align: 2,
    };

    pub fn describe(&self) -> String {
        let kind = match self.kind {
            SampleKind::U8 => "u8",
            SampleKind::I16 => "s16",
            SampleKind::I24 => "s24",
            SampleKind::I32 => "s32",
            SampleKind::F32 => "f32",
        };
        format!("{} Hz {} ch {}", self.rate, self.channels, kind)
    }

    /// The 18-byte `WAVEFORMATEX` (cbSize 0) for a plain PCM16 format.
    pub fn waveformatex_pcm16(rate: u32, channels: u16) -> [u8; 18] {
        let block = channels * 2;
        let mut b = [0u8; 18];
        b[0..2].copy_from_slice(&1u16.to_le_bytes());
        b[2..4].copy_from_slice(&channels.to_le_bytes());
        b[4..8].copy_from_slice(&rate.to_le_bytes());
        b[8..12].copy_from_slice(&(rate * u32::from(block)).to_le_bytes());
        b[12..14].copy_from_slice(&block.to_le_bytes());
        b[14..16].copy_from_slice(&16u16.to_le_bytes());
        b
    }
}

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Parses a `WAVEFORMATEX` or `WAVEFORMATEXTENSIBLE` (also a WAV `fmt `
/// chunk, which has the same layout).
pub fn parse_waveformat(b: &[u8]) -> Result<Format, String> {
    if b.len() < 16 {
        return Err("audio format too short".into());
    }
    let mut tag = u16_at(b, 0);
    let channels = u16_at(b, 2);
    let rate = u32_at(b, 4);
    let block_align = u16_at(b, 12);
    let bits = u16_at(b, 14);
    if tag == WAVE_FORMAT_EXTENSIBLE {
        // cbSize >= 22: wValidBitsPerSample, dwChannelMask, SubFormat GUID
        // whose Data1 is the plain format tag (KSDATAFORMAT_SUBTYPE_PCM = 1,
        // _IEEE_FLOAT = 3).
        if b.len() < 40 {
            return Err("extensible audio format too short".into());
        }
        tag = u32_at(b, 24) as u16;
    }
    if channels == 0 || rate == 0 || block_align == 0 {
        return Err(format!("invalid audio format ({channels} ch, {rate} Hz)"));
    }
    let kind = match (tag, bits) {
        (WAVE_FORMAT_PCM, 8) => SampleKind::U8,
        (WAVE_FORMAT_PCM, 16) => SampleKind::I16,
        (WAVE_FORMAT_PCM, 24) => SampleKind::I24,
        (WAVE_FORMAT_PCM, 32) => SampleKind::I32,
        (WAVE_FORMAT_IEEE_FLOAT, 32) => SampleKind::F32,
        _ => return Err(format!("unsupported audio format (tag {tag:#x}, {bits} bits)")),
    };
    if usize::from(block_align) < kind.bytes() * usize::from(channels) {
        return Err("audio format block size is smaller than its samples".into());
    }
    Ok(Format {
        rate,
        channels,
        kind,
        block_align,
    })
}

#[inline]
fn sample_at(b: &[u8], kind: SampleKind) -> f32 {
    match kind {
        SampleKind::U8 => (f32::from(b[0]) - 128.0) / 128.0,
        SampleKind::I16 => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
        SampleKind::I24 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
        SampleKind::I32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        SampleKind::F32 => {
            let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            if v.is_finite() { v } else { 0.0 }
        }
    }
}

/// -1..1 float to PCM16 with rounding and clipping.
#[inline]
pub fn f32_to_i16(v: f32) -> i16 {
    (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16
}

/// How channels become mono. Stereo is averaged. More than two channels
/// means a microphone array (discrete channels with no speaker positions):
/// channel 0 is taken, because macOS found a downmix of such layouts can give
/// all-zero buffers and summing beamformer outputs out of phase can cancel.
pub fn mono_rule(channels: u16) -> &'static str {
    match channels {
        1 => "mono",
        2 => "stereo average",
        _ => "channel 0 of array",
    }
}

/// Interleaved device frames -> 24 kHz (or any rate) mono PCM16.
pub struct Converter {
    fmt: Format,
    resampler: Resampler,
    mono: Vec<f32>,
    resampled: Vec<f32>,
}

impl Converter {
    pub fn new(fmt: Format, out_rate: u32) -> Result<Self, String> {
        Ok(Self {
            fmt,
            resampler: Resampler::new(fmt.rate, out_rate)?,
            mono: Vec::new(),
            resampled: Vec::new(),
        })
    }

    pub fn format(&self) -> Format {
        self.fmt
    }

    /// `bytes` holds whole frames; a trailing partial frame is ignored.
    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<i16>) {
        let fmt = self.fmt;
        let block = usize::from(fmt.block_align);
        let sb = fmt.kind.bytes();
        self.mono.clear();
        // Fast path: already the target format.
        if fmt.kind == SampleKind::I16 && fmt.channels == 1 && self.resampler.is_passthrough() {
            out.extend(bytes.chunks_exact(2).map(|p| i16::from_le_bytes([p[0], p[1]])));
            return;
        }
        for frame in bytes.chunks_exact(block) {
            let v = match fmt.channels {
                1 => sample_at(frame, fmt.kind),
                2 => 0.5 * (sample_at(frame, fmt.kind) + sample_at(&frame[sb..], fmt.kind)),
                _ => sample_at(frame, fmt.kind),
            };
            self.mono.push(v);
        }
        self.finish_block(out, false);
    }

    /// `frames` of silence (WASAPI `AUDCLNT_BUFFERFLAGS_SILENT`).
    pub fn push_silence(&mut self, frames: usize, out: &mut Vec<i16>) {
        self.mono.clear();
        self.mono.resize(frames, 0.0);
        self.finish_block(out, false);
    }

    /// Mono float input at the converter's input rate.
    pub fn push_mono_f32(&mut self, samples: &[f32], out: &mut Vec<i16>) {
        self.mono.clear();
        self.mono.extend_from_slice(samples);
        self.finish_block(out, false);
    }

    /// Flushes the resampler's look-ahead (end of capture).
    pub fn finish(&mut self, out: &mut Vec<i16>) {
        self.mono.clear();
        self.finish_block(out, true);
    }

    fn finish_block(&mut self, out: &mut Vec<i16>, end: bool) {
        self.resampled.clear();
        self.resampler.push(&self.mono, &mut self.resampled);
        if end {
            self.resampler.finish(&mut self.resampled);
        }
        out.extend(self.resampled.iter().map(|&v| f32_to_i16(v)));
    }
}

/// A RIFF/WAVE file: its format and the bytes of its `data` chunk.
pub fn parse_wav(b: &[u8]) -> Result<(Format, &[u8]), String> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("not a WAV stream".into());
    }
    let mut i = 12;
    let mut fmt = None;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let size = u32_at(b, i + 4) as usize;
        let body_start = i + 8;
        let body_end = body_start.saturating_add(size).min(b.len());
        let body = &b[body_start..body_end];
        if id == b"fmt " {
            fmt = Some(parse_waveformat(body)?);
        } else if id == b"data" {
            let f = fmt.ok_or("WAV data before its format")?;
            let whole = body.len() / usize::from(f.block_align) * usize::from(f.block_align);
            return Ok((f, &body[..whole]));
        }
        // Chunks are word-aligned.
        i = body_start.saturating_add(size).saturating_add(size & 1);
    }
    Err("WAV stream has no data".into())
}

/// Settings page for the microphone privacy switches.
pub const MIC_PRIVACY_URI: &str = "ms-settings:privacy-microphone";

pub const E_ACCESSDENIED: u32 = 0x8007_0005;
pub const E_NOTFOUND: u32 = 0x8007_0490;
pub const AUDCLNT_E_DEVICE_INVALIDATED: u32 = 0x8889_0004;
pub const AUDCLNT_E_UNSUPPORTED_FORMAT: u32 = 0x8889_0008;
pub const AUDCLNT_E_DEVICE_IN_USE: u32 = 0x8889_000A;
pub const AUDCLNT_E_ENDPOINT_CREATE_FAILED: u32 = 0x8889_000F;
pub const AUDCLNT_E_SERVICE_NOT_RUNNING: u32 = 0x8889_0010;

/// One sentence for the user about a failed audio call. `what` is the
/// device kind ("microphone" or "speakers").
pub fn describe_hresult(code: u32, what: &str) -> String {
    match code {
        E_ACCESSDENIED if what == "microphone" => format!(
            "Windows is blocking the microphone for desktop apps. Turn on \"Microphone access\" and \"Let desktop apps access your microphone\" in Settings > Privacy & security > Microphone ({MIC_PRIVACY_URI}), then try again."
        ),
        E_ACCESSDENIED => format!("Windows denied access to the {what}."),
        E_NOTFOUND => format!("No {what} found. Connect one or enable it in Settings > System > Sound."),
        AUDCLNT_E_DEVICE_INVALIDATED => format!("The {what} was disconnected or disabled."),
        AUDCLNT_E_DEVICE_IN_USE => format!(
            "Another app is using the {what} in exclusive mode. Close it or turn off exclusive mode in the device's Sound properties."
        ),
        AUDCLNT_E_ENDPOINT_CREATE_FAILED => {
            format!("Windows could not open the {what}. Unplug it and plug it back in.")
        }
        AUDCLNT_E_SERVICE_NOT_RUNNING => {
            "The Windows Audio service is not running. Start it in Services (Audiosrv) or restart the computer.".into()
        }
        AUDCLNT_E_UNSUPPORTED_FORMAT => format!("The {what} does not support any format Freefall can use."),
        _ => format!("Could not use the {what} (error {code:#010x})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extensible(rate: u32, channels: u16, bits: u16, sub: u32) -> Vec<u8> {
        let block = channels * bits / 8;
        let mut b = vec![0u8; 40];
        b[0..2].copy_from_slice(&0xFFFEu16.to_le_bytes());
        b[2..4].copy_from_slice(&channels.to_le_bytes());
        b[4..8].copy_from_slice(&rate.to_le_bytes());
        b[8..12].copy_from_slice(&(rate * u32::from(block)).to_le_bytes());
        b[12..14].copy_from_slice(&block.to_le_bytes());
        b[14..16].copy_from_slice(&bits.to_le_bytes());
        b[16..18].copy_from_slice(&22u16.to_le_bytes());
        b[18..20].copy_from_slice(&bits.to_le_bytes());
        b[24..28].copy_from_slice(&sub.to_le_bytes());
        b
    }

    #[test]
    fn parses_common_mix_formats() {
        let f = parse_waveformat(&extensible(48_000, 2, 32, 3)).unwrap();
        assert_eq!(
            f,
            Format {
                rate: 48_000,
                channels: 2,
                kind: SampleKind::F32,
                block_align: 8
            }
        );
        let f = parse_waveformat(&extensible(44_100, 4, 32, 1)).unwrap();
        assert_eq!(f.kind, SampleKind::I32);
        let f = parse_waveformat(&Format::waveformatex_pcm16(24_000, 1)).unwrap();
        assert_eq!(f, Format::BRAIN);
        assert!(parse_waveformat(&extensible(48_000, 2, 32, 0x55)).is_err());
        assert!(parse_waveformat(&[0; 8]).is_err());
    }

    #[test]
    fn stereo_float_48k_to_brain_format() {
        let fmt = Format {
            rate: 48_000,
            channels: 2,
            kind: SampleKind::F32,
            block_align: 8,
        };
        let mut c = Converter::new(fmt, 24_000).unwrap();
        let mut bytes = Vec::new();
        for i in 0..48_000 {
            let v = (0.5 * (2.0 * std::f64::consts::PI * 500.0 * i as f64 / 48_000.0).sin()) as f32;
            bytes.extend_from_slice(&v.to_le_bytes()); // left
            bytes.extend_from_slice(&v.to_le_bytes()); // right
        }
        let mut out = Vec::new();
        for piece in bytes.chunks(8 * 480) {
            c.push(piece, &mut out);
        }
        c.finish(&mut out);
        assert_eq!(out.len(), 24_000);
        let peak = out[100..out.len() - 100]
            .iter()
            .map(|v| v.unsigned_abs())
            .max()
            .unwrap();
        assert!((16_000..=16_500).contains(&peak), "{peak}");
    }

    #[test]
    fn array_takes_channel_zero() {
        // 4-channel array where only channel 0 carries signal, the others
        // carry its inverse (a downmix would cancel to zero).
        let fmt = Format {
            rate: 24_000,
            channels: 4,
            kind: SampleKind::I16,
            block_align: 8,
        };
        let mut c = Converter::new(fmt, 24_000).unwrap();
        let mut bytes = Vec::new();
        for v in [1000i16, -2000, 3000] {
            bytes.extend_from_slice(&v.to_le_bytes());
            for _ in 0..3 {
                bytes.extend_from_slice(&(-v).to_le_bytes());
            }
        }
        let mut out = Vec::new();
        c.push(&bytes, &mut out);
        assert_eq!(out, vec![1000, -2000, 3000]);
    }

    #[test]
    fn sample_kinds_scale() {
        assert_eq!(sample_at(&[0x00, 0x00, 0x80], SampleKind::I24), -1.0);
        assert!((sample_at(&[0xFF, 0xFF, 0x7F], SampleKind::I24) - 1.0).abs() < 1e-6);
        assert_eq!(sample_at(&[0, 0, 0, 0x80], SampleKind::I32), -1.0);
        assert_eq!(sample_at(&[128], SampleKind::U8), 0.0);
        assert_eq!(sample_at(&f32::NAN.to_le_bytes(), SampleKind::F32), 0.0);
        assert_eq!(f32_to_i16(2.0), 32767);
        assert_eq!(f32_to_i16(-2.0), -32768);
    }

    #[test]
    fn wav_roundtrip() {
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF\0\0\0\0WAVE");
        w.extend_from_slice(b"LIST");
        w.extend_from_slice(&3u32.to_le_bytes());
        w.extend_from_slice(&[1, 2, 3, 0]); // odd size + pad byte
        w.extend_from_slice(b"fmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&Format::waveformatex_pcm16(22_050, 1)[..16]);
        w.extend_from_slice(b"data");
        w.extend_from_slice(&6u32.to_le_bytes());
        w.extend_from_slice(&[1, 0, 2, 0, 3, 0]);
        let (f, data) = parse_wav(&w).unwrap();
        assert_eq!(f.rate, 22_050);
        assert_eq!(data, &[1, 0, 2, 0, 3, 0]);
        assert!(parse_wav(b"nope").is_err());
    }

    #[test]
    fn access_denied_points_to_privacy_settings() {
        let t = describe_hresult(E_ACCESSDENIED, "microphone");
        assert!(t.contains("ms-settings:privacy-microphone"));
        assert!(t.contains("desktop apps"));
        assert!(describe_hresult(0x8000_4005, "speakers").contains("0x80004005"));
    }
}
