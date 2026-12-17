//! Is this computer playing sound? (S17)
//!
//! While the wake word stream is open, a thread reads the peak meter
//! (`IAudioMeterInformation::GetPeakValue`) of every active output device
//! every 25 ms and keeps the last 30 s of readings. It records nothing and
//! plays nothing: a peak is one number per device, the loudest sample the
//! device just played. The controller asks for the readings over the time
//! the name and the request were heard (`controller::wakesound`).
//!
//! The device list is read again every 2 s, so a new default device or a
//! headset plugged in is followed. A device that cannot be read leaves a
//! hole in the readings, which the controller counts as "cannot tell".

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{DEVICE_STATE_ACTIVE, IMMDevice, eRender};
use windows::Win32::System::Com::CLSCTX_ALL;

use super::com::{self, ComGuard};

const EVERY: Duration = Duration::from_millis(25);
const RELIST: Duration = Duration::from_secs(2);
const KEEP: Duration = Duration::from_secs(30);
/// More output devices than this: the rest are not read.
const MAX_DEVICES: usize = 8;

#[derive(Default)]
struct Readings {
    list: VecDeque<(Instant, f32)>,
}

/// The output peak meter thread; stops when dropped.
pub struct OutputMeter {
    readings: Arc<Mutex<Readings>>,
    quit: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl OutputMeter {
    pub fn start() -> Result<OutputMeter, String> {
        let readings: Arc<Mutex<Readings>> = Arc::default();
        let quit = Arc::new(AtomicBool::new(false));
        let (r, q) = (readings.clone(), quit.clone());
        let thread = std::thread::Builder::new()
            .name("heffy-output-meter".into())
            .spawn(move || run(&r, &q))
            .map_err(|e| format!("the output meter did not start: {e}"))?;
        Ok(OutputMeter {
            readings,
            quit,
            thread: Some(thread),
        })
    }

    /// (when, loudest peak of any output device) since `since`.
    pub fn since(&self, since: Instant) -> Vec<(Instant, f32)> {
        lock(&self.readings).list.iter().filter(|(t, _)| *t >= since).copied().collect()
    }
}

impl Drop for OutputMeter {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn meters() -> Vec<IAudioMeterInformation> {
    let Ok(en) = com::enumerator() else { return Vec::new() };
    let Ok(all) = (unsafe { en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }) else {
        return Vec::new();
    };
    let n = unsafe { all.GetCount() }.unwrap_or(0) as usize;
    (0..n.min(MAX_DEVICES))
        .filter_map(|i| unsafe { all.Item(i as u32) }.ok())
        .filter_map(|d: IMMDevice| unsafe { d.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) }.ok())
        .collect()
}

fn run(readings: &Mutex<Readings>, quit: &AtomicBool) {
    let Ok(_com) = ComGuard::mta() else { return };
    let mut devices = Vec::new();
    let mut listed: Option<Instant> = None;
    while !quit.load(Ordering::SeqCst) {
        let now = Instant::now();
        if listed.is_none_or(|t| now.duration_since(t) >= RELIST) {
            devices = meters();
            listed = Some(now);
        }
        // One failed device: no reading this round (a hole, "cannot tell").
        let mut peak = Some(0.0f32);
        for m in &devices {
            match unsafe { m.GetPeakValue() } {
                Ok(p) if p.is_finite() => peak = peak.map(|q| q.max(p)),
                _ => peak = None,
            }
        }
        if devices.is_empty() {
            peak = None;
            listed = None;
        }
        {
            let mut r = lock(readings);
            if let Some(p) = peak {
                r.list.push_back((now, p));
            }
            while r.list.front().is_some_and(|(t, _)| now.duration_since(*t) > KEEP) {
                r.list.pop_front();
            }
        }
        std::thread::sleep(EVERY);
    }
}
