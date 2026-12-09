//! Accès à l'audio Windows (WASAPI) :
//! - liste des applis qui ont une session audio (FiveM, Discord, Chrome…)
//! - capture du son d'UNE appli (« process loopback », Windows 10 2004+ / 11)
//! - capture du micro, ou de tout le son du PC (secours)

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    AudioSessionStateExpired, DEVICE_STATE_ACTIVE, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient,
    IAudioClient, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, WAVEFORMATEX, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IAgileObject, IAgileObject_Impl,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::{HSTRING, Interface, PCWSTR, Ref, implement};

use super::ring::{CH, RATE};

pub fn co_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

pub fn process_alive(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let _ = GetExitCodeProcess(h, &mut code);
        let _ = CloseHandle(h);
        code == 259 // STILL_ACTIVE
    }
}

/// (pid, exe) de toutes les sessions audio actives, sur toutes les sorties.
pub fn list_audio_apps() -> windows::core::Result<Vec<(u32, String)>> {
    let mut out: Vec<(u32, String)> = Vec::new();
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let coll = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..coll.GetCount()? {
            let Ok(dev) = coll.Item(i) else { continue };
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(se) = mgr.GetSessionEnumerator() else { continue };
            for j in 0..se.GetCount().unwrap_or(0) {
                let Ok(c) = se.GetSession(j) else { continue };
                let Ok(c2) = c.cast::<IAudioSessionControl2>() else { continue };
                if c2.GetState().map(|s| s == AudioSessionStateExpired).unwrap_or(true) {
                    continue;
                }
                if c2.IsSystemSoundsSession() == S_OK {
                    continue;
                }
                let Ok(pid) = c2.GetProcessId() else { continue };
                if pid != 0 && !out.iter().any(|(p, _)| *p == pid) {
                    if let Some(exe) = crate::wincapture::exe_of(pid) {
                        out.push((pid, exe));
                    }
                }
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ fin d'activation asynchrone
#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Done(Arc<(Mutex<bool>, Condvar)>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _op: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let (m, c) = &*self.0;
        *m.lock().unwrap() = true;
        c.notify_all();
        Ok(())
    }
}

impl IAgileObject_Impl for Done_Impl {}

/// Même disposition mémoire que PROPVARIANT avec vt = VT_BLOB.
#[repr(C)]
struct BlobVariant {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    cb: u32,
    data: *mut u8,
}

fn pcm_format() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: 1, // PCM
        nChannels: CH as u16,
        nSamplesPerSec: RATE as u32,
        nAvgBytesPerSec: (RATE * CH * 2) as u32,
        nBlockAlign: (CH * 2) as u16,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

/// Une capture en cours (appli, micro ou tout le PC), toujours en 48 kHz stéréo int16.
pub struct Capture {
    client: IAudioClient,
    cap: IAudioCaptureClient,
}

impl Capture {
    fn init(client: IAudioClient, loopback: bool) -> windows::core::Result<Self> {
        unsafe {
            let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if loopback {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 5_000_000, 0, &pcm_format(), None)?;
            let cap: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Capture { client, cap })
        }
    }

    /// Son d'un processus (et de ses enfants).
    pub fn process(pid: u32) -> windows::core::Result<Self> {
        unsafe {
            // sur le tas : si Windows répond en retard, ces données doivent encore exister
            let mut params = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
                ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
                Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                    ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                        TargetProcessId: pid,
                        ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                    },
                },
            });
            let pv = Box::new(BlobVariant {
                vt: 65, // VT_BLOB
                r1: 0,
                r2: 0,
                r3: 0,
                cb: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                data: &mut *params as *mut _ as *mut u8,
            });
            let sig = Arc::new((Mutex::new(false), Condvar::new()));
            let handler: IActivateAudioInterfaceCompletionHandler = Done(sig.clone()).into();
            let path = HSTRING::from("VAD\\Process_Loopback");
            let op = ActivateAudioInterfaceAsync(
                PCWSTR(path.as_ptr()),
                &IAudioClient::IID,
                Some(&*pv as *const BlobVariant as *const PROPVARIANT),
                &handler,
            )?;
            let (m, c) = &*sig;
            let (done, _) = c.wait_timeout_while(m.lock().unwrap_or_else(|e| e.into_inner()), Duration::from_secs(5), |d| !*d).unwrap_or_else(|e| e.into_inner());
            if !*done {
                // Windows n'a pas fini : il peut encore lire ces paramètres plus tard, on ne les rend pas
                Box::leak(pv);
                Box::leak(params);
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(0x8000_000Eu32 as i32)));
            }
            let mut hr = windows::core::HRESULT(0);
            let mut unk = None;
            op.GetActivateResult(&mut hr, &mut unk)?;
            hr.ok()?;
            let client: IAudioClient = unk.ok_or_else(windows::core::Error::empty)?.cast()?;
            Self::init(client, true)
        }
    }

    /// Micro par défaut (mic = true) ou tout le son du PC (mic = false).
    pub fn default_device(mic: bool) -> windows::core::Result<(Self, String)> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let dev = en.GetDefaultAudioEndpoint(if mic { eCapture } else { eRender }, eConsole)?;
            let id = dev.GetId()?;
            let ids = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0 as *const _));
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
            Ok((Self::init(client, !mic)?, ids))
        }
    }

    pub fn default_id(mic: bool) -> String {
        unsafe {
            let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
                return String::new();
            };
            let Ok(dev) = en.GetDefaultAudioEndpoint(if mic { eCapture } else { eRender }, eConsole) else {
                return String::new();
            };
            let Ok(id) = dev.GetId() else { return String::new() };
            let s = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0 as *const _));
            s
        }
    }

    /// Tout ce qui est disponible maintenant (entrelacé), vide si rien.
    pub fn read(&self, out: &mut Vec<i16>) -> windows::core::Result<()> {
        out.clear();
        unsafe {
            loop {
                let next = self.cap.GetNextPacketSize()?;
                if next == 0 {
                    break;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                self.cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let n = frames as usize * CH;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    out.extend(std::iter::repeat_n(0i16, n));
                } else {
                    out.extend_from_slice(std::slice::from_raw_parts(data as *const i16, n));
                }
                self.cap.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}
