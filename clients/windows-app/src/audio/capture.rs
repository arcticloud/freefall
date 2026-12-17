//! Microphone capture: WASAPI shared mode, event-driven, on its own MTA thread.
//!
//! Format: we ask Windows for 24 kHz mono PCM16 directly
//! (`AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`), which runs the engine's own
//! resampler. Arrays with more than two channels skip that and open in the
//! mix format, so we take channel 0 ourselves (see `convert::mono_rule`);
//! a device that refuses the conversion gets the same treatment. Setting
//! `FREEFALL_AUDIO_NO_AUTOCONVERT=1` forces our own path (for testing it).
//!
//! Failures never hang or panic: `start` returns the first open error as a
//! sentence for the user (blocked by privacy settings, no mic, in use), and
//! later problems arrive as [`MicEvent`]s. When following the default device,
//! a default change or a disconnect reopens the new default; a chosen device
//! that disappears ends capture with `MicEvent::Failed`.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
    IMMDevice, IMMDeviceEnumerator, WAVEFORMATEX, eCapture,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows::Win32::System::Threading::WaitForMultipleObjects;

use super::chunk::Chunker;
use super::com::{self, ComGuard, Event};
use super::convert::{
    AUDCLNT_E_DEVICE_INVALIDATED, Converter, E_ACCESSDENIED, Format, describe_hresult, mono_rule, parse_waveformat,
};
use super::level::LevelMeter;
use super::watch::{AudioWatch, Verdict};
use crate::contracts::{AUDIO_RATE, MicSource};

/// What happens to the microphone besides PCM and levels.
#[derive(Clone, Debug, PartialEq)]
pub enum MicEvent {
    /// Capture runs on `name`. `format` is what Windows delivers and how it is
    /// turned into 24 kHz mono. `bluetooth`: opening it switched a headset to
    /// the hands-free profile (narrow-band audio until the mic closes).
    /// `muted`: the Windows mute switch for this mic is on (PCM arrives, all
    /// silence).
    Opened {
        name: String,
        format: String,
        bluetooth: bool,
        muted: bool,
    },
    /// The chosen microphone is gone; capture uses the default instead.
    UsingDefault { name: String },
    /// The default microphone changed (or was unplugged) and capture moved to
    /// the new one.
    Switched { name: String },
    /// No audio for 2 s (once per stall).
    Stalled { seconds: f64 },
    /// Audio is arriving again after `Stalled`.
    Recovered,
    /// Capture ended by itself (disconnect, 12 s without audio). Text for the
    /// user. The final partial chunk has been delivered; `stop()` is still
    /// safe to call.
    Failed(String),
}

pub type EventFn = Box<dyn FnMut(MicEvent) + Send>;

/// Time to wait for the first open (a Bluetooth headset switching profiles
/// can take a few seconds).
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Shared-mode buffer: room for scheduling hiccups; latency is set by the
/// engine period (10 ms), not by this.
const BUFFER_HNS: i64 = 2_000_000;
const DEFAULT_CHECK: Duration = Duration::from_secs(1);

pub struct WasapiMic {
    events: Arc<Mutex<Option<EventFn>>>,
    running: Option<Running>,
}

struct Running {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Default for WasapiMic {
    fn default() -> Self {
        Self::new()
    }
}

impl WasapiMic {
    pub fn new() -> Self {
        Self {
            events: Arc::new(Mutex::new(None)),
            running: None,
        }
    }

    /// Receives [`MicEvent`]s from the capture thread.
    pub fn set_events(&mut self, f: EventFn) {
        if let Ok(mut g) = self.events.lock() {
            *g = Some(f);
        }
    }
}

impl Drop for WasapiMic {
    fn drop(&mut self) {
        let _ = MicSource::stop(self);
    }
}

impl MicSource for WasapiMic {
    fn start(
        &mut self,
        device: Option<&str>,
        on_chunk: Box<dyn FnMut(Vec<u8>) + Send>,
        on_level: Box<dyn FnMut(f32) + Send>,
    ) -> Result<(), String> {
        let _ = self.stop();
        let stop = Arc::new(Event::new()?);
        let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let ctx = Ctx {
            want: device.map(str::to_owned).filter(|s| !s.is_empty()),
            stop: stop.clone(),
            events: self.events.clone(),
            on_chunk,
            on_level,
        };
        let thread = std::thread::Builder::new()
            .name("freefall-mic".into())
            .spawn(move || capture_thread(ctx, tx))
            .map_err(|e| format!("could not start the microphone thread: {e}"))?;
        match rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => {
                self.running = Some(Running {
                    stop,
                    thread: Some(thread),
                });
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                // Stuck in the driver: tell the thread to give up when it
                // returns, do not block the caller on it.
                stop.set();
                Err("The microphone did not start within 10 seconds. Unplug it and plug it back in, or pick another microphone.".into())
            }
        }
    }

    fn stop(&mut self) -> Result<(), String> {
        let Some(mut r) = self.running.take() else {
            return Ok(());
        };
        r.stop.set();
        if let Some(t) = r.thread.take() {
            t.join().map_err(|_| "the microphone thread crashed".to_string())?;
        }
        Ok(())
    }
}

struct Ctx {
    want: Option<String>,
    stop: Arc<Event>,
    events: Arc<Mutex<Option<EventFn>>>,
    on_chunk: Box<dyn FnMut(Vec<u8>) + Send>,
    on_level: Box<dyn FnMut(f32) + Send>,
}

impl Ctx {
    fn emit(&self, e: MicEvent) {
        if let Ok(mut g) = self.events.lock() {
            if let Some(f) = g.as_mut() {
                f(e);
            }
        }
    }
}

/// Chunks and levels across device sessions (a device switch keeps the
/// chunk boundary going).
struct Pipeline {
    chunker: Chunker,
    meter: LevelMeter,
    samples: Vec<i16>,
}

impl Pipeline {
    fn feed(&mut self, ctx: &mut Ctx) {
        self.chunker.push(&self.samples, &mut ctx.on_chunk);
        self.meter.push(&self.samples, &mut ctx.on_level);
        self.samples.clear();
    }
}

struct Session {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: Event,
    conv: Converter,
    block: usize,
    id: String,
    name: String,
    format: String,
    bluetooth: bool,
    muted: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

impl Session {
    fn opened(&self) -> MicEvent {
        MicEvent::Opened {
            name: self.name.clone(),
            format: self.format.clone(),
            bluetooth: self.bluetooth,
            muted: self.muted,
        }
    }

    /// Reads every packet waiting in the endpoint buffer. Returns frames read.
    fn drain(&mut self, out: &mut Vec<i16>) -> windows::core::Result<usize> {
        let mut total = 0;
        loop {
            let n = unsafe { self.capture.GetNextPacketSize()? };
            if n == 0 {
                return Ok(total);
            }
            let mut data = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            unsafe { self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)? };
            let frames_us = frames as usize;
            if frames_us > 0 {
                if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                    self.conv.push_silence(frames_us, out);
                } else {
                    let bytes = unsafe { std::slice::from_raw_parts(data, frames_us * self.block) };
                    self.conv.push(bytes, out);
                }
            }
            unsafe { self.capture.ReleaseBuffer(frames)? };
            total += frames_us;
        }
    }
}

fn mic_err(e: &windows::core::Error) -> String {
    describe_hresult(com::hr(e), "microphone")
}

/// Reads and frees the mix format.
fn mix_format(client: &IAudioClient) -> windows::core::Result<(Format, Vec<u8>)> {
    unsafe {
        let p = client.GetMixFormat()?;
        let len = 18 + usize::from((*p).cbSize);
        let raw = std::slice::from_raw_parts(p as *const u8, len).to_vec();
        CoTaskMemFree(Some(p as *const _));
        let fmt = parse_waveformat(&raw)
            .map_err(|e| windows::core::Error::new(windows::core::HRESULT(0x8889_0008u32 as i32), e))?;
        Ok((fmt, raw))
    }
}

fn activate(dev: &IMMDevice) -> windows::core::Result<IAudioClient> {
    unsafe { dev.Activate::<IAudioClient>(CLSCTX_ALL, None) }
}

fn open_session(dev: &IMMDevice) -> Result<Session, String> {
    let client = activate(dev).map_err(|e| mic_err(&e))?;
    let (mix, mix_raw) = mix_format(&client).map_err(|e| mic_err(&e))?;
    let force_own = std::env::var("FREEFALL_AUDIO_NO_AUTOCONVERT").is_ok_and(|v| v == "1");
    let base = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;

    let mut chosen: Option<(IAudioClient, Format, String)> = None;
    if mix.channels <= 2 && !force_own {
        let want = Format::waveformatex_pcm16(AUDIO_RATE, 1);
        let flags = base | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let r = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                BUFFER_HNS,
                0,
                want.as_ptr() as *const WAVEFORMATEX,
                None,
            )
        };
        match r {
            Ok(()) => {
                chosen = Some((
                    client,
                    Format::BRAIN,
                    format!("{} -> 24000 Hz mono s16 (Windows converts)", mix.describe()),
                ))
            }
            Err(e) if com::hr(&e) == E_ACCESSDENIED => return Err(mic_err(&e)),
            // Refused: a failed Initialize leaves the client unusable, so
            // the mix-format path below activates a fresh one.
            Err(_) => {}
        }
    }
    let (client, fmt, format) = match chosen {
        Some(c) => c,
        None => {
            let client = activate(dev).map_err(|e| mic_err(&e))?;
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    base,
                    BUFFER_HNS,
                    0,
                    mix_raw.as_ptr() as *const WAVEFORMATEX,
                    None,
                )
            }
            .map_err(|e| mic_err(&e))?;
            let desc = format!("{} ({}) -> 24000 Hz mono s16", mix.describe(), mono_rule(mix.channels));
            (client, mix, desc)
        }
    };
    let conv = Converter::new(fmt, AUDIO_RATE)?;
    let capture: IAudioCaptureClient = unsafe { client.GetService() }.map_err(|e| mic_err(&e))?;
    let event = Event::new()?;
    unsafe { client.SetEventHandle(event.0) }.map_err(|e| mic_err(&e))?;
    unsafe { client.Start() }.map_err(|e| mic_err(&e))?;
    Ok(Session {
        client,
        capture,
        event,
        conv,
        block: usize::from(fmt.block_align),
        id: com::device_id(dev),
        name: com::friendly_name(dev),
        format,
        bluetooth: com::is_bluetooth(dev),
        muted: com::volume(dev).is_some_and(|(_, m)| m),
    })
}

/// Opens the wanted device, or the default. The bool is true when the wanted
/// device was not usable and the default was opened instead.
fn open(en: &IMMDeviceEnumerator, want: Option<&str>) -> Result<(Session, bool), String> {
    if let Some(id) = want {
        match com::device_by_id(en, id)
            .map_err(|e| mic_err(&e))
            .and_then(|d| open_session(&d))
        {
            Ok(s) => return Ok((s, false)),
            // Privacy blocks every mic: say so instead of trying the default.
            Err(e) if e == describe_hresult(E_ACCESSDENIED, "microphone") => return Err(e),
            Err(_) => {}
        }
    }
    let dev = com::default_device(en, eCapture).map_err(|e| mic_err(&e))?;
    Ok((open_session(&dev)?, want.is_some()))
}

fn default_id(en: &IMMDeviceEnumerator) -> Option<String> {
    com::default_device(en, eCapture).ok().map(|d| com::device_id(&d))
}

enum Exit {
    Stopped,
    /// Default device changed, or ours was lost while following the default.
    Reopen,
    Failed(String),
}

fn capture_thread(mut ctx: Ctx, init: mpsc::SyncSender<Result<(), String>>) {
    let _com = match ComGuard::mta() {
        Ok(g) => g,
        Err(e) => {
            let _ = init.send(Err(e));
            return;
        }
    };
    let en = match com::enumerator() {
        Ok(en) => en,
        Err(e) => {
            let _ = init.send(Err(e));
            return;
        }
    };
    let (mut session, fell_back) = match open(&en, ctx.want.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            let _ = init.send(Err(e));
            return;
        }
    };
    // From here on `start` has returned Ok; problems are events.
    let _ = init.send(Ok(()));
    let mut follow_default = ctx.want.is_none() || fell_back;
    if fell_back {
        ctx.emit(MicEvent::UsingDefault {
            name: session.name.clone(),
        });
    }
    ctx.emit(session.opened());

    let mut pipe = Pipeline {
        chunker: Chunker::new(),
        meter: LevelMeter::default(),
        samples: Vec::with_capacity(4096),
    };
    let clock = Instant::now();
    let mut watch = AudioWatch::default();
    watch.start(0.0);
    let mut last_default_check = Instant::now();

    loop {
        let exit = run(
            &mut ctx,
            &mut session,
            &mut pipe,
            &mut watch,
            &clock,
            &en,
            follow_default,
            &mut last_default_check,
        );
        match exit {
            Exit::Stopped => break,
            Exit::Failed(msg) => {
                drop(session);
                finish(&mut ctx, &mut pipe);
                ctx.emit(MicEvent::Failed(msg));
                return;
            }
            Exit::Reopen => {
                // Keep what the old device gave us, then move on.
                let mut out = std::mem::take(&mut pipe.samples);
                session.conv.finish(&mut out);
                pipe.samples = out;
                pipe.feed(&mut ctx);
                let old = session.id.clone();
                drop(session);
                match reopen_default(&en, &ctx.stop) {
                    Some(Ok(s)) => {
                        session = s;
                        follow_default = true;
                        if session.id != old {
                            ctx.emit(MicEvent::Switched {
                                name: session.name.clone(),
                            });
                        }
                        ctx.emit(session.opened());
                    }
                    Some(Err(e)) => {
                        finish(&mut ctx, &mut pipe);
                        ctx.emit(MicEvent::Failed(e));
                        return;
                    }
                    None => {
                        // Stop arrived while waiting for a device.
                        finish(&mut ctx, &mut pipe);
                        return;
                    }
                }
            }
        }
    }
    // Stop: take what is still in the endpoint buffer (the last syllable).
    let mut out = std::mem::take(&mut pipe.samples);
    let _ = session.drain(&mut out);
    session.conv.finish(&mut out);
    pipe.samples = out;
    pipe.feed(&mut ctx);
    drop(session);
    finish(&mut ctx, &mut pipe);
}

fn finish(ctx: &mut Ctx, pipe: &mut Pipeline) {
    if let Some(tail) = pipe.chunker.flush() {
        (ctx.on_chunk)(tail);
    }
}

/// A disconnect makes Windows pick the next default within a moment; try for
/// about 2 s. None when stop was requested meanwhile.
fn reopen_default(en: &IMMDeviceEnumerator, stop: &Event) -> Option<Result<Session, String>> {
    let mut last = String::new();
    for _ in 0..8 {
        match com::default_device(en, eCapture)
            .map_err(|e| mic_err(&e))
            .and_then(|d| open_session(&d))
        {
            Ok(s) => return Some(Ok(s)),
            Err(e) => last = e,
        }
        let r = unsafe { WaitForMultipleObjects(&[stop.0], false, 250) };
        if r == WAIT_OBJECT_0 {
            return None;
        }
    }
    if last == describe_hresult(E_ACCESSDENIED, "microphone") {
        // Privacy was switched off mid-capture: that is the news, not a cable.
        return Some(Err(last));
    }
    Some(Err(format!("The microphone was disconnected. {last}")))
}

#[allow(clippy::too_many_arguments)]
fn run(
    ctx: &mut Ctx,
    s: &mut Session,
    pipe: &mut Pipeline,
    watch: &mut AudioWatch,
    clock: &Instant,
    en: &IMMDeviceEnumerator,
    follow_default: bool,
    last_default_check: &mut Instant,
) -> Exit {
    let lost = |e: windows::core::Error| {
        if follow_default {
            Exit::Reopen
        } else if com::hr(&e) == AUDCLNT_E_DEVICE_INVALIDATED {
            Exit::Failed(
                "The microphone was disconnected or disabled. Plug it back in or pick another one in Settings.".into(),
            )
        } else {
            Exit::Failed(mic_err(&e))
        }
    };
    loop {
        let handles = [s.event.0, ctx.stop.0];
        let r = unsafe { WaitForMultipleObjects(&handles, false, 100) };
        if r.0 == WAIT_OBJECT_0.0 + 1 {
            return Exit::Stopped;
        }
        if r == WAIT_OBJECT_0 || r == WAIT_TIMEOUT {
            match s.drain(&mut pipe.samples) {
                Ok(frames) => {
                    if frames > 0 && watch.pcm(clock.elapsed().as_secs_f64()) {
                        ctx.emit(MicEvent::Recovered);
                    }
                    if !pipe.samples.is_empty() {
                        pipe.feed(ctx);
                    }
                }
                Err(e) => return lost(e),
            }
        } else {
            return Exit::Failed("Waiting for the microphone failed.".into());
        }
        match watch.check(clock.elapsed().as_secs_f64()) {
            Verdict::Warn { stalled_for } => ctx.emit(MicEvent::Stalled { seconds: stalled_for }),
            Verdict::Stop { .. } => {
                return Exit::Failed("Microphone stopped: no sound from it for 12 seconds. Check that it is plugged in, or pick another microphone in Settings.".into());
            }
            Verdict::Healthy | Verdict::Stalled { .. } => {}
        }
        if follow_default && last_default_check.elapsed() >= DEFAULT_CHECK {
            *last_default_check = Instant::now();
            if let Some(id) = default_id(en) {
                if id != s.id {
                    return Exit::Reopen;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::CHUNK_BYTES;

    /// Real microphone: `FREEFALL_AUDIO_E2E=1 cargo test -p freefall-app e2e`.
    #[test]
    fn e2e_three_seconds_from_default_mic() {
        if std::env::var("FREEFALL_AUDIO_E2E").as_deref() != Ok("1") {
            return;
        }
        let sizes = Arc::new(Mutex::new(Vec::<usize>::new()));
        let levels = Arc::new(Mutex::new(0usize));
        let mut mic = WasapiMic::new();
        let s2 = sizes.clone();
        let l2 = levels.clone();
        mic.start(
            None,
            Box::new(move |c| s2.lock().unwrap().push(c.len())),
            Box::new(move |_| *l2.lock().unwrap() += 1),
        )
        .expect("default microphone opens");
        std::thread::sleep(Duration::from_secs(3));
        mic.stop().unwrap();
        let sizes = sizes.lock().unwrap();
        let full = sizes.iter().filter(|&&n| n == CHUNK_BYTES).count();
        assert!(full >= 70, "{full} full chunks in 3 s");
        // Only the very last chunk may be short.
        assert!(sizes[..sizes.len() - 1].iter().all(|&n| n == CHUNK_BYTES));
        assert!(*levels.lock().unwrap() >= 50);
    }

    /// A saved microphone that no longer exists falls back to the default.
    #[test]
    fn e2e_missing_device_uses_default() {
        if std::env::var("FREEFALL_AUDIO_E2E").as_deref() != Ok("1") {
            return;
        }
        let events = Arc::new(Mutex::new(Vec::new()));
        let e2 = events.clone();
        let mut mic = WasapiMic::new();
        mic.set_events(Box::new(move |e| e2.lock().unwrap().push(e)));
        mic.start(
            Some("{0.0.1.00000000}.{00000000-0000-0000-0000-000000000000}"),
            Box::new(|_| {}),
            Box::new(|_| {}),
        )
        .expect("falls back to the default microphone");
        std::thread::sleep(Duration::from_millis(200));
        mic.stop().unwrap();
        let events = events.lock().unwrap();
        assert!(
            matches!(events.first(), Some(MicEvent::UsingDefault { .. })),
            "{events:?}"
        );
        assert!(events.iter().any(|e| matches!(e, MicEvent::Opened { .. })));
    }

    #[test]
    fn e2e_own_conversion_path() {
        if std::env::var("FREEFALL_AUDIO_E2E").as_deref() != Ok("1") {
            return;
        }
        // Same as above through our converter (mix format, channel rule,
        // resampler). Env is process-wide; run with --test-threads=1 if
        // other audio tests run alongside.
        unsafe { std::env::set_var("FREEFALL_AUDIO_NO_AUTOCONVERT", "1") };
        let count = Arc::new(Mutex::new(0usize));
        let c2 = count.clone();
        let mut mic = WasapiMic::new();
        let r = mic.start(
            None,
            Box::new(move |c| {
                if c.len() == CHUNK_BYTES {
                    *c2.lock().unwrap() += 1
                }
            }),
            Box::new(|_| {}),
        );
        unsafe { std::env::remove_var("FREEFALL_AUDIO_NO_AUTOCONVERT") };
        r.expect("default microphone opens");
        std::thread::sleep(Duration::from_secs(3));
        mic.stop().unwrap();
        let n = *count.lock().unwrap();
        assert!(n >= 70, "{n} full chunks in 3 s");
    }
}
