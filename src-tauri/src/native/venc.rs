//! Encodeur H.264 de Windows (Media Foundation) : celui de la carte graphique (NVIDIA, AMD, Intel),
//! ou Ã  dÃ©faut l'encodeur logiciel de Windows (en 720p 30 i/s pour rester lÃ©ger).

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_UI4};
use windows::core::{GUID, Interface, PWSTR, Result};

use super::capture::Gpu;

/// Une image encodÃ©e (H.264 Â« Annex B Â»). `t` = heure (secondes, horloge de FlashRec).
pub struct Packet {
    pub t: f64,
    pub key: bool,
    pub data: Vec<u8>,
}

pub fn mf_start() {
    unsafe {
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    }
}

fn var_u32(v: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 { vt: VT_UI4, wReserved1: 0, wReserved2: 0, wReserved3: 0, Anonymous: VARIANT_0_0_0 { ulVal: v } }),
        },
    }
}

pub unsafe fn enum_mfts(cat: GUID, flags: MFT_ENUM_FLAG, major: GUID, inp: GUID, out: GUID) -> Vec<IMFActivate> {
    unsafe {
        let i = MFT_REGISTER_TYPE_INFO { guidMajorType: major, guidSubtype: inp };
        let o = MFT_REGISTER_TYPE_INFO { guidMajorType: major, guidSubtype: out };
        let mut pp: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut n = 0u32;
        if MFTEnumEx(cat, flags, Some(&i), Some(&o), &mut pp, &mut n).is_err() || pp.is_null() {
            return Vec::new();
        }
        let v = std::slice::from_raw_parts_mut(pp, n as usize).iter_mut().filter_map(|a| a.take()).collect();
        CoTaskMemFree(Some(pp as _));
        v
    }
}

fn friendly(a: &IMFActivate) -> String {
    unsafe {
        let mut p = PWSTR::null();
        let mut n = 0u32;
        if a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut n).is_ok() && !p.is_null() {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            return s;
        }
    }
    "Encodeur H.264".into()
}

/// Lit le contenu d'un Ã©chantillon Media Foundation.
pub fn sample_bytes(s: &IMFSample) -> Result<Vec<u8>> {
    unsafe {
        let b = s.ConvertToContiguousBuffer()?;
        let mut p: *mut u8 = std::ptr::null_mut();
        let mut len = 0u32;
        b.Lock(&mut p, None, Some(&mut len))?;
        let v = std::slice::from_raw_parts(p, len as usize).to_vec();
        b.Unlock()?;
        Ok(v)
    }
}

pub fn mem_sample(size: u32) -> Result<IMFSample> {
    unsafe {
        let s = MFCreateSample()?;
        s.AddBuffer(&MFCreateMemoryBuffer(size)?)?;
        Ok(s)
    }
}

/// Une sortie de l'encodeur. Ok(false) = il lui faut d'autres images.
pub fn take_output(mft: &IMFTransform, min_size: u32, out: &mut Vec<(i64, Vec<u8>)>) -> Result<bool> {
    loop {
        match take_output_once(mft, min_size, out)? {
            Some(r) => return Ok(r),
            None => continue, // format changÃ© : on redemande la mÃªme sortie
        }
    }
}

fn take_output_once(mft: &IMFTransform, min_size: u32, out: &mut Vec<(i64, Vec<u8>)>) -> Result<Option<bool>> {
    unsafe {
        let info = mft.GetOutputStreamInfo(0)?;
        let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;
        let mine = if provides { None } else { Some(mem_sample(info.cbSize.max(min_size))?) };
        let mut db = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(mine), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
        let mut status = 0u32;
        let r = mft.ProcessOutput(0, &mut db, &mut status);
        let sample = ManuallyDrop::take(&mut db[0].pSample);
        drop(ManuallyDrop::take(&mut db[0].pEvents));
        match r {
            Ok(()) => {
                if let Some(s) = sample {
                    let t = s.GetSampleTime().unwrap_or(0);
                    let data = sample_bytes(&s)?;
                    if !data.is_empty() {
                        out.push((t, data));
                    }
                }
                Ok(Some(true))
            }
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                let t = mft.GetOutputAvailableType(0, 0)?;
                mft.SetOutputType(0, &t, 0)?;
                Ok(None)
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(Some(false)),
            Err(e) => Err(e),
        }
    }
}

/// Conversion BGRA (taille quelconque) â†’ NV12 (taille de la vidÃ©o) par la carte, en gardant les proportions.
struct Conv {
    vctx: ID3D11VideoContext,
    vdev: ID3D11VideoDevice,
    en: ID3D11VideoProcessorEnumerator,
    vp: ID3D11VideoProcessor,
    input: Option<((usize, u32), ID3D11VideoProcessorInputView)>,
    outputs: Vec<ID3D11VideoProcessorOutputView>,
    bt601: bool,
}

impl Conv {
    fn new(gpu: &Gpu, w: u32, h: u32, targets: &[ID3D11Texture2D]) -> Result<Conv> {
        unsafe {
            let vdev: ID3D11VideoDevice = gpu.dev.cast()?;
            let vctx: ID3D11VideoContext = gpu.ctx.cast()?;
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputWidth: w,
                InputHeight: h,
                OutputWidth: w,
                OutputHeight: h,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                ..Default::default()
            };
            let en = vdev.CreateVideoProcessorEnumerator(&desc)?;
            let vp = vdev.CreateVideoProcessor(&en, 0)?;
            let mut outputs = Vec::new();
            for t in targets {
                let od = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
                };
                let mut v = None;
                vdev.CreateVideoProcessorOutputView(t, &en, &od, Some(&mut v))?;
                outputs.push(v.unwrap());
            }
            // RGB plein â†’ YUV BT.709 Â« TV Â» (ce qu'attendent les lecteurs vidÃ©o)
            vctx.VideoProcessorSetStreamColorSpace(&vp, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
            vctx.VideoProcessorSetOutputColorSpace(&vp, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0x14 });
            vctx.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            vctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
            Ok(Conv { vctx, vdev, en, vp, input: None, outputs, bt601: false })
        }
    }

    fn blt(&mut self, src: &ID3D11Texture2D, slice: u32, sw: u32, sh: u32, target: usize, w: u32, h: u32) -> Result<()> {
        unsafe {
            let key = (src.as_raw() as usize, slice);
            if self.input.as_ref().map(|i| i.0) != Some(key) {
                let id = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice } },
                };
                let mut v = None;
                self.vdev.CreateVideoProcessorInputView(src, &self.en, &id, Some(&mut v))?;
                self.input = Some((key, v.unwrap()));
                // image déjà en YUV (décodeur) : BT.709 « TV » ; sinon RGB plein
                let mut d = D3D11_TEXTURE2D_DESC::default();
                src.GetDesc(&mut d);
                let cs = match (d.Format == DXGI_FORMAT_NV12, self.bt601) {
                    (true, true) => 0x10,
                    (true, false) => 0x14,
                    _ => 0,
                };
                self.vctx.VideoProcessorSetStreamColorSpace(&self.vp, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: cs });
            }
            // garde les proportions (bandes noires si la fenÃªtre n'a pas la mÃªme forme)
            let s = (w as f64 / sw as f64).min(h as f64 / sh as f64);
            let (dw, dh) = ((sw as f64 * s).round() as i32, (sh as f64 * s).round() as i32);
            let (dx, dy) = ((w as i32 - dw) / 2, (h as i32 - dh) / 2);
            let srect = RECT { left: 0, top: 0, right: sw as i32, bottom: sh as i32 };
            let drect = RECT { left: dx, top: dy, right: dx + dw, bottom: dy + dh };
            let full = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            self.vctx.VideoProcessorSetStreamSourceRect(&self.vp, 0, true, Some(&srect));
            self.vctx.VideoProcessorSetStreamDestRect(&self.vp, 0, true, Some(&drect));
            self.vctx.VideoProcessorSetOutputTargetRect(&self.vp, true, Some(&full));
            let mut st = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.input.as_ref().unwrap().1.clone())),
                ..Default::default()
            };
            let r = self.vctx.VideoProcessorBlt(&self.vp, &self.outputs[target], 0, std::slice::from_ref(&st));
            ManuallyDrop::drop(&mut st.pInputSurface);
            r
        }
    }
}

const POOL: usize = 8;

pub struct VideoEnc {
    gpu: Gpu,
    mft: IMFTransform,
    events: Option<IMFMediaEventGenerator>,
    need: u32,
    pub hw: bool,
    pub name: String,
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    conv: Conv,
    pool: Vec<ID3D11Texture2D>,
    idx: usize,
    staging: Option<ID3D11Texture2D>,
    _manager: Option<IMFDXGIDeviceManager>,
    base: f64,
    pub dropped: u64,
    raw: Vec<(i64, Vec<u8>)>,
    /// export : attendre l'encodeur plutôt que sauter des images
    pub wait: bool,
}

/// DÃ©bit visÃ© selon la qualitÃ© choisie (bits par pixel et par image).
pub fn bitrate(w: u32, h: u32, fps: u32, quality: &str) -> u32 {
    let bpp = match quality {
        "balanced" => 0.07,
        "ultra" => 0.16,
        _ => 0.10,
    };
    ((w as f64 * h as f64 * fps as f64 * bpp) as u32).clamp(2_000_000, 80_000_000)
}

fn even(v: u32) -> u32 {
    (v.max(2)) & !1
}

impl VideoEnc {
    /// Essaie les encodeurs de la carte graphique, puis celui de Windows.
    /// Renvoie la taille rÃ©ellement utilisÃ©e (le logiciel est limitÃ© Ã  720p 30 i/s).
    pub fn new(gpu: &Gpu, w: u32, h: u32, fps: u32, quality: &str, skip_hw: usize) -> Result<VideoEnc> {
        Self::new_with(gpu, w, h, fps, quality, None, skip_hw)
    }

    /// `bits` : débit imposé (export à poids garanti), sinon selon la qualité.
    pub fn new_with(gpu: &Gpu, w: u32, h: u32, fps: u32, quality: &str, bits: Option<u32>, skip_hw: usize) -> Result<VideoEnc> {
        let (w, h) = (even(w), even(h));
        let hw_list = unsafe {
            enum_mfts(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, MFMediaType_Video, MFVideoFormat_NV12, MFVideoFormat_H264)
        };
        let mut last = windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        for a in hw_list.iter().skip(skip_hw) {
            match Self::open(gpu, a, true, w, h, fps, quality, bits) {
                Ok(e) => return Ok(e),
                Err(e) => {
                    crate::recorder::log_event(&format!("encodeur {} refusÃ© : {e}", friendly(a)));
                    last = e;
                }
            }
        }
        // secours : encodeur logiciel de Windows, rÃ©glÃ© lÃ©ger
        let sw = unsafe {
            enum_mfts(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, MFMediaType_Video, MFVideoFormat_NV12, MFVideoFormat_H264)
        };
        let s = (1280.0 / w as f64).min(720.0 / h as f64).min(1.0);
        let (sw_w, sw_h) = (even((w as f64 * s) as u32), even((h as f64 * s) as u32));
        for a in &sw {
            match Self::open(gpu, a, false, sw_w, sw_h, fps.min(30), quality, bits) {
                Ok(e) => return Ok(e),
                Err(e) => last = e,
            }
        }
        Err(last)
    }


    #[allow(clippy::too_many_arguments)]
    fn open(gpu: &Gpu, a: &IMFActivate, hw: bool, w: u32, h: u32, fps: u32, quality: &str, bits: Option<u32>) -> Result<VideoEnc> {
        unsafe {
            let mft: IMFTransform = a.ActivateObject()?;
            let mut manager = None;
            if hw {
                let attrs = mft.GetAttributes()?;
                attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                let mut token = 0u32;
                let mut m: Option<IMFDXGIDeviceManager> = None;
                MFCreateDXGIDeviceManager(&mut token, &mut m)?;
                let m = m.unwrap();
                m.ResetDevice(&gpu.dev, token)?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, m.as_raw() as usize)?;
                manager = Some(m);
            }
            let rate = bits.unwrap_or_else(|| bitrate(w, h, fps, quality));
            let ot = MFCreateMediaType()?;
            ot.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            ot.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            ot.SetUINT32(&MF_MT_AVG_BITRATE, rate)?;
            ot.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
            ot.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
            ot.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
            ot.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            ot.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            ot.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            ot.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            mft.SetOutputType(0, &ot, 0)?;
            let it = MFCreateMediaType()?;
            it.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            it.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            it.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
            it.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
            it.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
            it.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &it, 0)?;
            if let Ok(api) = mft.cast::<ICodecAPI>() {
                let _ = api.SetValue(&CODECAPI_AVEncCommonRateControlMode, &var_u32(eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32));
                let _ = api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &var_u32(rate));
                let _ = api.SetValue(&CODECAPI_AVEncMPVGOPSize, &var_u32(fps)); // une image clÃ© par seconde
                let _ = api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &var_u32(0));
            }
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let events = if hw { Some(mft.cast::<IMFMediaEventGenerator>()?) } else { None };
            let pool: Vec<ID3D11Texture2D> = (0..POOL).map(|_| gpu.texture(w, h, DXGI_FORMAT_NV12, false)).collect::<Result<_>>()?;
            let conv = Conv::new(gpu, w, h, &pool)?;
            let staging = if hw { None } else { Some(gpu.texture(w, h, DXGI_FORMAT_NV12, true)?) };
            let name = friendly(a);
            Ok(VideoEnc {
                gpu: gpu.clone(),
                mft,
                events,
                need: 0,
                hw,
                name,
                w,
                h,
                fps,
                conv,
                pool,
                idx: 0,
                staging,
                _manager: manager,
                base: crate::recorder::now(),
                dropped: 0,
                raw: Vec::new(),
                wait: false,
            })
        }
    }

    /// Encode une image (texture BGRA de taille sw Ã— sh) prise Ã  l'heure `t`.
    pub fn encode(&mut self, src: &ID3D11Texture2D, sw: u32, sh: u32, t: f64, out: &mut Vec<Packet>) -> Result<()> {
        self.encode_slice(src, 0, sw, sh, t, out)
    }

    /// Pareil, pour une image d'un tableau de textures (sortie du décodeur de la carte).
    pub fn encode_slice(&mut self, src: &ID3D11Texture2D, slice: u32, sw: u32, sh: u32, t: f64, out: &mut Vec<Packet>) -> Result<()> {
        unsafe {
            if self.hw {
                self.pump()?;
                while self.wait && self.need == 0 {
                    self.wait_event()?;
                }
                if self.need == 0 {
                    self.dropped += 1; // l'encodeur est en retard : on saute cette image
                    self.flush(out);
                    return Ok(());
                }
            }
            let i = self.idx;
            self.idx = (self.idx + 1) % POOL;
            self.conv.blt(src, slice, sw, sh, i, self.w, self.h)?;
            let sample = MFCreateSample()?;
            if self.hw {
                let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &self.pool[i], 0, false)?;
                if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                    if let Ok(n) = b2.GetContiguousLength() {
                        let _ = buf.SetCurrentLength(n);
                    }
                }
                sample.AddBuffer(&buf)?;
            } else {
                sample.AddBuffer(&self.nv12_to_memory(i)?)?;
            }
            let ts = ((t - self.base) * 1e7) as i64;
            sample.SetSampleTime(ts)?;
            sample.SetSampleDuration(10_000_000 / self.fps as i64)?;
            if self.hw {
                self.mft.ProcessInput(0, &sample, 0)?;
                self.need -= 1;
                self.pump()?;
            } else {
                if let Err(e) = self.mft.ProcessInput(0, &sample, 0) {
                    if e.code() != MF_E_NOTACCEPTING {
                        return Err(e);
                    }
                    while take_output(&self.mft, self.w * self.h, &mut self.raw)? {}
                    self.mft.ProcessInput(0, &sample, 0)?;
                }
                while take_output(&self.mft, self.w * self.h, &mut self.raw)? {}
            }
            self.flush(out);
            Ok(())
        }
    }

    fn flush(&mut self, out: &mut Vec<Packet>) {
        for (ts, data) in self.raw.drain(..) {
            let key = super::mp4::is_keyframe(&data);
            out.push(Packet { t: self.base + ts as f64 / 1e7, key, data });
        }
    }

    /// Attend (bloquant) un message de l'encodeur de la carte. Renvoie son type.
    unsafe fn wait_event(&mut self) -> Result<u32> {
        unsafe {
            let ev = self.events.clone().unwrap();
            let e = ev.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?;
            let t = e.GetType()?;
            if t == METransformNeedInput.0 as u32 {
                self.need += 1;
            } else if t == METransformHaveOutput.0 as u32 {
                take_output(&self.mft, self.w * self.h, &mut self.raw)?;
            }
            Ok(t)
        }
    }

    /// Fin : récupère les dernières images encore dans l'encodeur.
    pub fn finish(&mut self, out: &mut Vec<Packet>) -> Result<()> {
        unsafe {
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            if self.hw {
                let t0 = std::time::Instant::now();
                while t0.elapsed().as_secs() < 10 {
                    if self.wait_event()? == METransformDrainComplete.0 as u32 {
                        break;
                    }
                }
            } else {
                while take_output(&self.mft, self.w * self.h, &mut self.raw)? {}
            }
            self.flush(out);
            Ok(())
        }
    }

    /// Images d'entrée en YUV BT.601 (anciens clips).
    pub fn input_bt601(&mut self, on: bool) {
        self.conv.bt601 = on;
        self.conv.input = None;
    }

    /// Netteté renforcée par la carte graphique (si elle sait le faire).
    pub fn sharpen(&self, on: bool) {
        unsafe {
            let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
            if !on || self.conv.en.GetVideoProcessorCaps(&mut caps).is_err() || caps.FilterCaps & D3D11_VIDEO_PROCESSOR_FILTER_CAPS_EDGE_ENHANCEMENT.0 as u32 == 0 {
                return;
            }
            if let Ok(r) = self.conv.en.GetVideoProcessorFilterRange(D3D11_VIDEO_PROCESSOR_FILTER_EDGE_ENHANCEMENT) {
                let level = r.Default + (r.Maximum - r.Default) / 2;
                self.conv.vctx.VideoProcessorSetStreamFilter(&self.conv.vp, 0, D3D11_VIDEO_PROCESSOR_FILTER_EDGE_ENHANCEMENT, true, level);
            }
        }
    }

    /// Lit les messages de l'encodeur de la carte (il rÃ©clame des images / en rend).
    unsafe fn pump(&mut self) -> Result<()> {
        unsafe {
            let Some(ev) = self.events.clone() else { return Ok(()) };
            while let Ok(e) = ev.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                let t = e.GetType()?;
                if t == METransformNeedInput.0 as u32 {
                    self.need += 1;
                } else if t == METransformHaveOutput.0 as u32 {
                    take_output(&self.mft, self.w * self.h, &mut self.raw)?;
                }
            }
            Ok(())
        }
    }

    unsafe fn nv12_to_memory(&self, i: usize) -> Result<IMFMediaBuffer> {
        unsafe {
            let st = self.staging.as_ref().unwrap();
            self.gpu.ctx.CopyResource(st, &self.pool[i]);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.gpu.ctx.Map(st, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let (w, h) = (self.w as usize, self.h as usize);
            let size = w * h * 3 / 2;
            let buf = MFCreateMemoryBuffer(size as u32)?;
            let mut p: *mut u8 = std::ptr::null_mut();
            buf.Lock(&mut p, None, None)?;
            let src = m.pData as *const u8;
            let pitch = m.RowPitch as usize;
            for y in 0..h {
                std::ptr::copy_nonoverlapping(src.add(y * pitch), p.add(y * w), w);
            }
            let uv = src.add(pitch * h);
            for y in 0..h / 2 {
                std::ptr::copy_nonoverlapping(uv.add(y * pitch), p.add(w * h + y * w), w);
            }
            buf.Unlock()?;
            buf.SetCurrentLength(size as u32)?;
            self.gpu.ctx.Unmap(st, 0);
            Ok(buf)
        }
    }
}

impl Drop for VideoEnc {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }
}
