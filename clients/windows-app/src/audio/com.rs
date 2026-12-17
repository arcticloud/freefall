//! COM and MMDevice helpers shared by capture, render and TTS.
//!
//! Every audio thread initialises COM as MTA itself: WASAPI objects are
//! free-threaded, and the UI thread's STA (WebView2) must never be blocked by
//! audio calls or used to pump them.

use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::core::{GUID, PCWSTR, PWSTR};

use super::convert::describe_hresult;

/// `PKEY_Device_FriendlyName` ("Microphone (USB Audio)"). Defined here to
/// avoid pulling in the FunctionDiscovery feature for one key.
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};
/// The endpoint's parent device instance path (`{1}.BTHHFENUM\...` for a
/// Bluetooth hands-free endpoint, `{1}.USB\VID_...` for USB).
const PKEY_ENDPOINT_DEVICE_PATH: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc),
    pid: 2,
};

/// COM initialised as MTA on this thread for the guard's lifetime.
pub struct ComGuard {
    owned: bool,
}

impl ComGuard {
    pub fn mta() -> Result<Self, String> {
        // S_OK / S_FALSE: ours to uninitialise. RPC_E_CHANGED_MODE: the thread
        // is already STA; WASAPI still works there, just do not uninit.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { owned: true })
        } else if hr.0 as u32 == 0x8001_0106 {
            Ok(Self { owned: false })
        } else {
            Err(format!("COM initialisation failed ({:#010x})", hr.0 as u32))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.owned {
            unsafe { CoUninitialize() };
        }
    }
}

/// A Win32 auto-reset event. Kernel event handles are safe to signal and
/// wait on from any thread, hence Send + Sync.
pub struct Event(pub HANDLE);
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    pub fn new() -> Result<Self, String> {
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map(Event)
            .map_err(|e| format!("could not create an event: {e}"))
    }

    pub fn set(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn hr(e: &windows::core::Error) -> u32 {
    e.code().0 as u32
}

pub fn enumerator() -> Result<IMMDeviceEnumerator, String> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|e| {
        format!(
            "Windows audio is not available: {}",
            describe_hresult(hr(&e), "audio devices")
        )
    })
}

/// The default endpoint for `flow`, console role. Console (Sound settings'
/// "Default device") rather than communications: it is what the user picked
/// as their mic/speakers, it matches macOS's system default input, and
/// communication streams make Windows duck other apps' audio.
pub fn default_device(en: &IMMDeviceEnumerator, flow: EDataFlow) -> windows::core::Result<IMMDevice> {
    unsafe { en.GetDefaultAudioEndpoint(flow, eConsole) }
}

pub fn device_by_id(en: &IMMDeviceEnumerator, id: &str) -> windows::core::Result<IMMDevice> {
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { en.GetDevice(PCWSTR(wide.as_ptr())) }
}

fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = unsafe { p.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s
}

pub fn device_id(dev: &IMMDevice) -> String {
    unsafe { dev.GetId() }.map(take_pwstr).unwrap_or_default()
}

fn string_property(dev: &IMMDevice, key: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let mut pv = store.GetValue(key).ok()?;
        let s = PropVariantToStringAlloc(&pv).ok().map(take_pwstr);
        let _ = PropVariantClear(&mut pv);
        s.filter(|s| !s.is_empty())
    }
}

pub fn friendly_name(dev: &IMMDevice) -> String {
    string_property(dev, &PKEY_DEVICE_FRIENDLY_NAME).unwrap_or_else(|| "Unknown device".into())
}

/// The endpoint's device path, for diagnostics.
pub fn device_path(dev: &IMMDevice) -> Option<String> {
    string_property(dev, &PKEY_ENDPOINT_DEVICE_PATH)
}

/// True for a Bluetooth endpoint. Opening a Bluetooth headset's microphone
/// switches it from A2DP to the hands-free profile: playback drops to
/// narrow-band mono until the mic closes. The UI can warn about that.
pub fn is_bluetooth(dev: &IMMDevice) -> bool {
    let path = device_path(dev).unwrap_or_default().to_ascii_uppercase();
    let name = friendly_name(dev).to_ascii_lowercase();
    path.contains("BTHENUM") || path.contains("BTHHFENUM") || path.contains("BTHLE") || name.contains("hands-free")
}

/// The endpoint's Windows volume (0..1) and mute switch. A mic muted here
/// delivers PCM of silence, which the stall watchdog rightly does not flag,
/// so the UI needs this to explain "I hear nothing".
pub fn volume(dev: &IMMDevice) -> Option<(f32, bool)> {
    unsafe {
        let v: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
        Some((v.GetMasterVolumeLevelScalar().ok()?, v.GetMute().ok()?.as_bool()))
    }
}

/// Active capture endpoints as (id, friendly name); empty on any error.
pub fn list(flow: EDataFlow) -> Vec<(String, String)> {
    let Ok(_com) = ComGuard::mta() else { return Vec::new() };
    let Ok(en) = enumerator() else { return Vec::new() };
    let Ok(coll) = (unsafe { en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }) else {
        return Vec::new();
    };
    let n = unsafe { coll.GetCount() }.unwrap_or(0);
    (0..n)
        .filter_map(|i| unsafe { coll.Item(i) }.ok())
        .map(|d| (device_id(&d), friendly_name(&d)))
        .filter(|(id, _)| !id.is_empty())
        .collect()
}

pub fn list_inputs() -> Vec<(String, String)> {
    list(eCapture)
}
