//! Voice playback: 24 kHz mono PCM16 into the default render device.
//!
//! `play` only appends to a queue and wakes the render thread (MTA, WASAPI
//! shared, event-driven, ~40 ms device buffer), so the caller (the brain
//! session's reader) never blocks on audio. `flush` empties the queue and
//! stops + resets the stream, dropping what the device buffer still holds:
//! barge-in silences the voice within a few milliseconds.
//!
//! The device is opened on the first sound and released after 2 s of quiet,
//! so an idle app holds no audio stream (no "in use" icon, and a Bluetooth
//! headset is not kept awake). The default device is followed: a switch or an
//! unplug reopens on the next default. Errors drop audio, never panic.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioClock, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, WAVEFORMATEX, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows::Win32::System::Threading::WaitForMultipleObjects;

use super::com::{self, ComGuard, Event};
use super::convert::{Format, SampleKind, describe_hresult, f32_to_i16, parse_waveformat};
use super::pcm::split_pcm;
use super::resample::Resampler;
use crate::contracts::{AUDIO_RATE, VoiceSink};

/// Device buffer: low latency for barge-in, enough for a busy scheduler.
const BUFFER_HNS: i64 = 400_000;
/// Close the device after this long with nothing to play.
const IDLE_CLOSE: Duration = Duration::from_secs(2);
/// Longest queue kept (10 min); beyond it the oldest audio is dropped.
const MAX_QUEUE: usize = AUDIO_RATE as usize * 600;
const DEFAULT_CHECK: Duration = Duration::from_secs(1);

#[derive(Default)]
struct State {
    queue: VecDeque<i16>,
    flush: bool,
    quit: bool,
    /// Nothing queued and the device has played everything.
    idle: bool,
    last_error: Option<String>,
}

struct Shared {
    state: Mutex<State>,
    idle_cv: Condvar,
    wake: Event,
}

/// Plays the brain's voice (protocol kind 3) and spoken replies.
pub struct VoicePlayer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    /// Odd trailing byte of the last `play` call.
    odd: Option<u8>,
}

impl VoicePlayer {
    pub fn new() -> Result<Self, String> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                idle: true,
                ..State::default()
            }),
            idle_cv: Condvar::new(),
            wake: Event::new()?,
        });
        Ok(Self {
            shared,
            thread: None,
            odd: None,
        })
    }

    fn ensure_thread(&mut self) {
        if self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        let shared = self.shared.clone();
        match std::thread::Builder::new()
            .name("heffy-voice".into())
            .spawn(move || render_thread(shared))
        {
            Ok(t) => self.thread = Some(t),
            Err(e) => self.set_error(format!("could not start the voice thread: {e}")),
        }
    }

    fn set_error(&self, e: String) {
        if let Ok(mut s) = self.shared.state.lock() {
            s.last_error = Some(e);
        }
    }

    /// The last playback problem (device missing, blocked), for the log.
    pub fn take_error(&self) -> Option<String> {
        self.shared.state.lock().ok().and_then(|mut s| s.last_error.take())
    }

    /// Queued audio not yet handed to the device, in milliseconds.
    pub fn queued_ms(&self) -> u64 {
        self.shared
            .state
            .lock()
            .map(|s| s.queue.len() as u64 * 1000 / u64::from(AUDIO_RATE))
            .unwrap_or(0)
    }

    pub fn is_idle(&self) -> bool {
        self.shared.state.lock().map(|s| s.idle).unwrap_or(true)
    }

    /// Blocks until everything queued has been played, or `timeout`.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let Ok(g) = self.shared.state.lock() else { return true };
        match self.shared.idle_cv.wait_timeout_while(g, timeout, |s| !s.idle) {
            Ok((g, _)) => g.idle,
            Err(_) => true,
        }
    }

    /// Queues samples (already 24 kHz mono).
    pub fn play_samples(&mut self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        if let Ok(mut s) = self.shared.state.lock() {
            s.queue.extend(samples.iter().copied());
            let over = s.queue.len().saturating_sub(MAX_QUEUE);
            if over > 0 {
                s.queue.drain(..over);
            }
            s.idle = false;
        }
        self.ensure_thread();
        self.shared.wake.set();
    }
}

impl VoiceSink for VoicePlayer {
    fn is_playing(&self) -> bool {
        !self.is_idle()
    }

    fn play(&mut self, pcm: &[u8]) {
        let samples = split_pcm(&mut self.odd, pcm);
        self.play_samples(&samples);
    }

    fn flush(&mut self) {
        self.odd = None;
        if let Ok(mut s) = self.shared.state.lock() {
            s.queue.clear();
            s.flush = true;
        }
        self.shared.wake.set();
    }
}

impl Drop for VoicePlayer {
    fn drop(&mut self) {
        if let Ok(mut s) = self.shared.state.lock() {
            s.quit = true;
            s.queue.clear();
        }
        self.shared.wake.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    /// The device's own clock, on the shared `Instant` scale: where the
    /// frames just handed over start sounding (issue #12).
    clock: super::own_spans::DeviceClock,
    audio_clock: IAudioClock,
    event: Event,
    fmt: Format,
    frames: u32,
    resampler: Resampler,
    /// Mono samples at the device rate, ready to write.
    pending: VecDeque<f32>,
    scratch_in: Vec<f32>,
    scratch_out: Vec<f32>,
    started: bool,
    id: String,
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

fn spk_err(e: &windows::core::Error) -> String {
    describe_hresult(com::hr(e), "speakers")
}

fn open_output(dev: &IMMDevice) -> Result<Output, String> {
    let activate = || unsafe { dev.Activate::<IAudioClient>(CLSCTX_ALL, None) }.map_err(|e| spk_err(&e));
    let base = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    let client = activate()?;
    let want = Format::waveformatex_pcm16(AUDIO_RATE, 1);
    let flags = base | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    let auto = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            BUFFER_HNS,
            0,
            want.as_ptr() as *const WAVEFORMATEX,
            None,
        )
    };
    let (client, fmt) = match auto {
        Ok(()) => (client, Format::BRAIN),
        Err(_) => {
            // Windows would not convert: open in the mix format and convert
            // here (resample 24 kHz -> device rate, copy to every channel).
            let client = activate()?;
            let raw = unsafe {
                let p = client.GetMixFormat().map_err(|e| spk_err(&e))?;
                let len = 18 + usize::from((*p).cbSize);
                let raw = std::slice::from_raw_parts(p as *const u8, len).to_vec();
                CoTaskMemFree(Some(p as *const _));
                raw
            };
            let fmt = parse_waveformat(&raw)?;
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    base,
                    BUFFER_HNS,
                    0,
                    raw.as_ptr() as *const WAVEFORMATEX,
                    None,
                )
            }
            .map_err(|e| spk_err(&e))?;
            (client, fmt)
        }
    };
    let frames = unsafe { client.GetBufferSize() }.map_err(|e| spk_err(&e))?;
    let render: IAudioRenderClient = unsafe { client.GetService() }.map_err(|e| spk_err(&e))?;
    let audio_clock: IAudioClock = unsafe { client.GetService() }.map_err(|e| spk_err(&e))?;
    let event = Event::new()?;
    unsafe { client.SetEventHandle(event.0) }.map_err(|e| spk_err(&e))?;
    Ok(Output {
        client,
        render,
        clock: super::own_spans::DeviceClock::new(),
        audio_clock,
        event,
        fmt,
        frames,
        resampler: Resampler::new(AUDIO_RATE, fmt.rate)?,
        pending: VecDeque::new(),
        scratch_in: Vec::new(),
        scratch_out: Vec::new(),
        started: false,
        id: com::device_id(dev),
    })
}

impl Output {
    /// When the frames just handed to the device start sounding: WASAPI's
    /// device position (raw QPC ticks) on the shared clock. None: the device
    /// clock could not be read or does not line up with `now`.
    fn handover_time(&self) -> Option<Instant> {
        let mut pos = 0u64;
        let mut qpc = 0u64;
        unsafe { self.audio_clock.GetPosition(&mut pos, Some(&mut qpc)) }.ok()?;
        if pos == 0 || qpc == 0 {
            return None;
        }
        let qpc = i64::try_from(qpc).ok()?;
        super::own_spans::trusted(self.clock.instant_at_qpc(qpc), Instant::now())
    }

    /// Moves queued audio into the device buffer. Returns the device padding
    /// (frames still to be played) after writing.
    fn fill(&mut self, shared: &Shared) -> windows::core::Result<u32> {
        let padding = unsafe { self.client.GetCurrentPadding()? };
        let free = self.frames.saturating_sub(padding) as usize;
        // Pull enough 24 kHz samples to cover the free space at device rate.
        if self.pending.len() < free {
            let need_out = free - self.pending.len();
            let need_in = (need_out as u64 * u64::from(AUDIO_RATE)).div_ceil(u64::from(self.fmt.rate)) as usize + 64;
            self.scratch_in.clear();
            if let Ok(mut s) = shared.state.lock() {
                let n = need_in.min(s.queue.len());
                self.scratch_in
                    .extend(s.queue.drain(..n).map(|v| f32::from(v) / 32768.0));
            }
            if !self.scratch_in.is_empty() {
                self.scratch_out.clear();
                self.resampler.push(&self.scratch_in, &mut self.scratch_out);
                self.pending.extend(self.scratch_out.iter().copied());
            }
        }
        let n = free.min(self.pending.len());
        if n == 0 {
            return Ok(padding);
        }
        unsafe {
            let p = self.render.GetBuffer(n as u32)?;
            let ch = usize::from(self.fmt.channels);
            let block = usize::from(self.fmt.block_align);
            let sb = self.fmt.kind.bytes();
            let buf = std::slice::from_raw_parts_mut(p, n * block);
            for (frame, v) in buf.chunks_exact_mut(block).zip(self.pending.drain(..n)) {
                for c in 0..ch {
                    let dst = &mut frame[c * sb..(c + 1) * sb];
                    match self.fmt.kind {
                        SampleKind::F32 => dst.copy_from_slice(&v.to_le_bytes()),
                        SampleKind::I16 => dst.copy_from_slice(&f32_to_i16(v).to_le_bytes()),
                        SampleKind::I24 => {
                            let s = ((v.clamp(-1.0, 1.0) * 8_388_607.0) as i32).to_le_bytes();
                            dst.copy_from_slice(&s[..3]);
                        }
                        SampleKind::I32 => dst
                            .copy_from_slice(&((f64::from(v.clamp(-1.0, 1.0)) * 2_147_483_647.0) as i32).to_le_bytes()),
                        SampleKind::U8 => dst[0] = ((v.clamp(-1.0, 1.0) * 127.0) + 128.0) as u8,
                    }
                }
            }
            self.render.ReleaseBuffer(n as u32, 0)?;
            // 026-L2-own-audio (issue #12): every sound handed to the device
            // records the span it will sound for, so `wakesound::verdict` can
            // leave Heffy's own sounds out. A new sound that goes through the
            // render device registers itself.
            if n > 0 {
                let dur = Duration::from_secs_f64(n as f64 / f64::from(self.fmt.rate));
                let start = self.handover_time().unwrap_or_else(Instant::now);
                super::own_spans::register(start, dur);
            }
        }
        Ok(padding + n as u32)
    }

    fn reset(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = self.client.Reset();
        }
        self.started = false;
        self.pending.clear();
        self.resampler.reset();
    }
}

fn default_id(en: &IMMDeviceEnumerator) -> Option<String> {
    com::default_device(en, eRender).ok().map(|d| com::device_id(&d))
}

fn render_thread(shared: Arc<Shared>) {
    let set_idle = |idle: bool, err: Option<String>| {
        if let Ok(mut s) = shared.state.lock() {
            s.idle = idle && s.queue.is_empty();
            if err.is_some() {
                s.last_error = err;
            }
            if s.idle {
                shared.idle_cv.notify_all();
            }
        }
    };
    let drop_queue = |e: String| {
        if let Ok(mut s) = shared.state.lock() {
            s.queue.clear();
            s.idle = true;
            s.last_error = Some(e);
            shared.idle_cv.notify_all();
        }
    };
    let _com = match ComGuard::mta() {
        Ok(g) => g,
        Err(e) => return drop_queue(e),
    };
    let en = match com::enumerator() {
        Ok(en) => en,
        Err(e) => return drop_queue(e),
    };
    let mut out: Option<Output> = None;
    let mut quiet_since: Option<Instant> = None;
    let mut last_default_check = Instant::now();
    loop {
        match &out {
            Some(o) if o.started => unsafe { WaitForMultipleObjects(&[shared.wake.0, o.event.0], false, 100) },
            _ => unsafe { WaitForMultipleObjects(&[shared.wake.0], false, 1000) },
        };
        let (quit, flush, has_data) = match shared.state.lock() {
            Ok(mut s) => (s.quit, std::mem::take(&mut s.flush), !s.queue.is_empty()),
            Err(_) => (true, false, false),
        };
        if quit {
            return;
        }
        if flush {
            if let Some(o) = out.as_mut() {
                o.reset();
            }
        }
        if out.is_none() {
            if !has_data {
                set_idle(true, None);
                continue;
            }
            let opened = com::default_device(&en, eRender)
                .map_err(|e| spk_err(&e))
                .and_then(|d| open_output(&d));
            match opened {
                Ok(o) => {
                    out = Some(o);
                    last_default_check = Instant::now();
                }
                Err(e) => {
                    // No speakers: drop this audio rather than spin on it.
                    drop_queue(e);
                    continue;
                }
            }
        }
        let Some(o) = out.as_mut() else { continue };
        match o.fill(&shared) {
            Ok(padding) => {
                if !o.started && padding > 0 {
                    if unsafe { o.client.Start() }.is_err() {
                        out = None;
                        continue;
                    }
                    o.started = true;
                }
                let empty = padding == 0 && o.pending.is_empty() && !has_data;
                if empty {
                    set_idle(true, None);
                    let since = *quiet_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= IDLE_CLOSE {
                        out = None;
                        quiet_since = None;
                        continue;
                    }
                } else {
                    quiet_since = None;
                }
            }
            Err(e) => {
                // Device lost (unplugged, default switched mid-write): reopen
                // on the next default if anything is still queued.
                set_idle(false, Some(spk_err(&e)));
                out = None;
                continue;
            }
        }
        if last_default_check.elapsed() >= DEFAULT_CHECK {
            last_default_check = Instant::now();
            if let (Some(o), Some(id)) = (out.as_ref(), default_id(&en)) {
                if id != o.id {
                    out = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::pcm::tone;

    /// `HEFFY_AUDIO_E2E=1`: a quiet 0.3 s beep on the default speakers,
    /// then flush mid-way leaves the player idle at once.
    #[test]
    fn e2e_play_and_flush() {
        if std::env::var("HEFFY_AUDIO_E2E").as_deref() != Ok("1") {
            return;
        }
        let mut p = VoicePlayer::new().unwrap();
        p.play_samples(&tone(660.0, 0.3, 0.05));
        assert!(p.wait_idle(Duration::from_secs(3)), "{:?}", p.take_error());
        p.play_samples(&tone(660.0, 5.0, 0.05));
        std::thread::sleep(Duration::from_millis(150));
        let t = Instant::now();
        p.flush();
        assert!(p.wait_idle(Duration::from_secs(1)));
        assert!(t.elapsed() < Duration::from_millis(300), "flush took {:?}", t.elapsed());
    }
}
