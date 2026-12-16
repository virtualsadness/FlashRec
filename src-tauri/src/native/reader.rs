//! Lecture des clips sans FFmpeg : infos du MP4 (lues directement dans le fichier),
//! puis son et images décodés par Windows (Media Foundation).

use std::io::{Read, Seek, SeekFrom};
use std::mem::ManuallyDrop;
use std::path::Path;

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Variant::VT_I8;
use windows::core::{GUID, HSTRING, Interface, Result};

// ================================================================== infos du MP4
pub struct Probe {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub tracks: Vec<String>,
    /// la vidéo est en H.264 (sinon : HEVC ou autre)
    pub h264: bool,
    /// couleurs en BT.601 (anciens clips) plutôt que BT.709
    pub bt601: bool,
}

fn be32(b: &[u8], i: usize) -> u32 {
    b.get(i..i + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}
fn be64(b: &[u8], i: usize) -> u64 {
    b.get(i..i + 8).map(|s| u64::from_be_bytes(s.try_into().unwrap())).unwrap_or(0)
}

/// Enfants d'une boîte MP4 : (type, contenu).
fn boxes(b: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut v = Vec::new();
    let mut i = 0;
    while i + 8 <= b.len() {
        let mut size = be32(b, i) as usize;
        let kind: [u8; 4] = b[i + 4..i + 8].try_into().unwrap();
        let mut head = 8;
        if size == 1 {
            size = be64(b, i + 8) as usize;
            head = 16;
        } else if size == 0 {
            size = b.len() - i;
        }
        if size < head || i + size > b.len() {
            break;
        }
        v.push((kind, &b[i + head..i + size]));
        i += size;
    }
    v
}
fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).into_iter().find(|(k, _)| k == kind).map(|(_, c)| c)
}

/// Lit la boîte « moov » (où qu'elle soit dans le fichier).
fn read_moov(p: &Path) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(p)?;
    let len = f.metadata()?.len();
    let mut pos = 0u64;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8])?;
        let mut size = be32(&h, 0) as u64;
        let mut head = 8;
        if size == 1 {
            f.read_exact(&mut h[8..16])?;
            size = be64(&h, 8);
            head = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < head {
            break;
        }
        if &h[4..8] == b"moov" {
            let mut b = vec![0u8; (size - head) as usize];
            f.read_exact(&mut b)?;
            return Ok(b);
        }
        pos += size;
    }
    Err(std::io::Error::other("pas de moov"))
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

pub fn probe(p: &Path) -> std::result::Result<Probe, String> {
    let moov = read_moov(p).map_err(|_| "Fichier vidéo illisible".to_string())?;
    let mut pr = Probe { duration: 0.0, width: 1920, height: 1080, fps: 60.0, tracks: Vec::new(), h264: true, bt601: false };
    if let Some(m) = child(&moov, b"mvhd") {
        let (ts, d) = if m[0] == 1 { (be32(m, 20), be64(m, 24)) } else { (be32(m, 12), be32(m, 16) as u64) };
        if ts > 0 {
            pr.duration = d as f64 / ts as f64;
        }
    }
    for (k, trak) in boxes(&moov) {
        if &k != b"trak" {
            continue;
        }
        let Some(mdia) = child(trak, b"mdia") else { continue };
        let hdlr = child(mdia, b"hdlr").unwrap_or(&[]);
        let kind = hdlr.get(8..12).unwrap_or(&[]);
        let (ts, dur) = child(mdia, b"mdhd")
            .map(|m| if m[0] == 1 { (be32(m, 20), be64(m, 24)) } else { (be32(m, 12), be32(m, 16) as u64) })
            .unwrap_or((0, 0));
        let stbl = child(mdia, b"minf").and_then(|m| child(m, b"stbl")).unwrap_or(&[]);
        if kind == b"vide" {
            if let Some(t) = child(trak, b"tkhd") {
                let n = t.len();
                pr.width = be32(t, n - 8) >> 16;
                pr.height = be32(t, n - 4) >> 16;
            }
            if let Some(sd) = child(stbl, b"stsd") {
                pr.h264 = sd.get(12..16) == Some(b"avc1") || sd.get(12..16) == Some(b"avc3");
                if let Some(i) = sd.windows(8).position(|w| w == b"colrnclx") {
                    let m = sd.get(i + 12..i + 14).map(|b| u16::from_be_bytes([b[0], b[1]])).unwrap_or(1);
                    pr.bt601 = m == 5 || m == 6;
                }
            }
            let count: u64 = child(stbl, b"stts")
                .map(|s| (0..be32(s, 4) as usize).map(|i| be32(s, 8 + i * 8) as u64).sum())
                .unwrap_or(0);
            if ts > 0 && dur > 0 && count > 0 {
                pr.fps = (count as f64 / (dur as f64 / ts as f64) * 100.0).round() / 100.0;
            }
        } else if kind == b"soun" {
            let mut name = child(trak, b"udta").and_then(|u| child(u, b"name")).map(cstr).unwrap_or_default();
            if name.is_empty() {
                name = cstr(hdlr.get(20..).unwrap_or(&[]));
                if name == "SoundHandler" || name.starts_with("Core Media") {
                    name.clear();
                }
            }
            if name.is_empty() {
                name = format!("Piste {}", pr.tracks.len() + 1);
            }
            pr.tracks.push(name);
        }
    }
    Ok(pr)
}

// ================================================================== décodage par Windows
pub struct Reader {
    r: IMFSourceReader,
    _manager: Option<IMFDXGIDeviceManager>,
    pub video: Option<u32>,
    pub audio: Vec<u32>,
}

/// Flux vidéo et son. Les pistes son sont remises dans l'ordre du fichier (numéro de piste) :
/// Windows ne les présente pas forcément dans cet ordre.
fn streams(r: &IMFSourceReader) -> Result<(Option<u32>, Vec<u32>)> {
    unsafe {
        let (mut video, mut audio) = (None, Vec::new());
        let mut i = 0u32;
        while let Ok(t) = r.GetNativeMediaType(i, 0) {
            match t.GetGUID(&MF_MT_MAJOR_TYPE)? {
                g if g == MFMediaType_Video && video.is_none() => video = Some(i),
                g if g == MFMediaType_Audio => audio.push(i),
                _ => {}
            }
            i += 1;
        }
        let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
        if r.GetServiceForStream(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &GUID::zeroed(), &IMFMediaSource::IID, &mut p).is_ok() && !p.is_null() {
            let src = IMFMediaSource::from_raw(p);
            if let Ok(pd) = src.CreatePresentationDescriptor() {
                let id = |k: u32| -> u32 {
                    let mut sel = windows::core::BOOL(0);
                    let mut sd: Option<IMFStreamDescriptor> = None;
                    if pd.GetStreamDescriptorByIndex(k, &mut sel, &mut sd).is_ok() {
                        sd.and_then(|d| d.GetStreamIdentifier().ok()).unwrap_or(k)
                    } else {
                        k
                    }
                };
                audio.sort_by_key(|&k| id(k));
            }
        }
        Ok((video, audio))
    }
}

pub struct Frame {
    pub t: f64,
    pub bgra: Vec<u8>,
    pub w: u32,
    pub h: u32,
}

fn pv_i64(v: i64) -> PROPVARIANT {
    PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 { vt: VT_I8, wReserved1: 0, wReserved2: 0, wReserved3: 0, Anonymous: PROPVARIANT_0_0_0 { hVal: v } }),
        },
    }
}

impl Reader {
    /// `rgb` : décoder la vidéo en images BGRA (sinon : son, ou vidéo compressée telle quelle).
    pub fn open(p: &Path, rgb: bool) -> Result<Reader> {
        unsafe {
            let mut a: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut a, 2)?;
            let a = a.unwrap();
            if rgb {
                a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            }
            let r = MFCreateSourceReaderFromURL(&HSTRING::from(p.as_os_str()), &a)?;
            let (video, audio) = streams(&r)?;
            Ok(Reader { r, _manager: None, video, audio })
        }
    }

    /// Décodage par la carte graphique : les images restent dans la carte (textures NV12).
    pub fn open_gpu(p: &Path, dev: &windows::Win32::Graphics::Direct3D11::ID3D11Device) -> Result<Reader> {
        unsafe {
            let mut token = 0u32;
            let mut m: Option<IMFDXGIDeviceManager> = None;
            MFCreateDXGIDeviceManager(&mut token, &mut m)?;
            let m = m.unwrap();
            m.ResetDevice(dev, token)?;
            let mut a: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut a, 3)?;
            let a = a.unwrap();
            a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &m)?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            let r = MFCreateSourceReaderFromURL(&HSTRING::from(p.as_os_str()), &a)?;
            let (video, audio) = streams(&r)?;
            let rd = Reader { r, _manager: Some(m), video, audio };
            let st = rd.video.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            rd.only(st)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            rd.r.SetCurrentMediaType(st, None, &t)?;
            Ok(rd)
        }
    }

    /// Image suivante décodée par la carte : (heure, texture, index dans le tableau, échantillon à garder).
    pub fn next_gpu(&self, stream: u32) -> Result<Option<(f64, windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, u32, IMFSample)>> {
        let Some((t, s)) = self.next(stream)? else { return Ok(None) };
        unsafe {
            let b = s.GetBufferByIndex(0)?;
            let d: IMFDXGIBuffer = b.cast()?;
            let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
            d.GetResource(&windows::Win32::Graphics::Direct3D11::ID3D11Texture2D::IID, &mut p)?;
            let tex = windows::Win32::Graphics::Direct3D11::ID3D11Texture2D::from_raw(p);
            let idx = d.GetSubresourceIndex()?;
            Ok(Some((t, tex, idx, s)))
        }
    }

    pub fn is_gpu(&self) -> bool {
        self._manager.is_some()
    }

    /// Ne lit que ce flux-là.
    pub fn only(&self, stream: u32) -> Result<()> {
        unsafe {
            self.r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            self.r.SetStreamSelection(stream, true)
        }
    }

    pub fn want_pcm(&self, stream: u32) -> Result<()> {
        unsafe {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
            self.r.SetCurrentMediaType(stream, None, &t)
        }
    }

    pub fn want_rgb(&self, stream: u32) -> Result<()> {
        unsafe {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            self.r.SetCurrentMediaType(stream, None, &t)
        }
    }

    pub fn seek(&self, t: f64) -> Result<()> {
        let mut v = pv_i64((t.max(0.0) * 1e7) as i64);
        unsafe {
            let r = self.r.SetCurrentPosition(&GUID::zeroed(), &v);
            ManuallyDrop::drop(&mut v.Anonymous.Anonymous);
            r
        }
    }

    /// Échantillon suivant : (heure en s, échantillon). None = fin.
    pub fn next(&self, stream: u32) -> Result<Option<(f64, IMFSample)>> {
        unsafe {
            loop {
                let (mut flags, mut ts) = (0u32, 0i64);
                let mut s: Option<IMFSample> = None;
                self.r.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut s))?;
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
                if let Some(s) = s {
                    return Ok(Some((ts as f64 / 1e7, s)));
                }
            }
        }
    }

    pub fn frame_size(&self, stream: u32) -> Result<(u32, u32)> {
        unsafe {
            let v = self.r.GetCurrentMediaType(stream)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
            Ok(((v >> 32) as u32, v as u32))
        }
    }

    /// En-têtes H.264 (SPS, PPS) du flux vidéo d'origine.
    pub fn sequence_header(&self, stream: u32) -> Vec<u8> {
        unsafe {
            let Ok(t) = self.r.GetNativeMediaType(stream, 0) else { return Vec::new() };
            let n = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).unwrap_or(0);
            let mut b = vec![0u8; n as usize];
            if n == 0 || t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut b, None).is_err() {
                return Vec::new();
            }
            b
        }
    }

    /// Image suivante en BGRA (lignes serrées).
    pub fn next_frame(&self, stream: u32, size: (u32, u32)) -> Result<Option<Frame>> {
        let Some((t, s)) = self.next(stream)? else { return Ok(None) };
        unsafe {
            let buf = s.ConvertToContiguousBuffer()?;
            let (w, h) = size;
            let row = w as usize * 4;
            let mut out = vec![0u8; row * h as usize];
            if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                let mut p: *mut u8 = std::ptr::null_mut();
                let mut pitch = 0i32;
                b2.Lock2D(&mut p, &mut pitch)?;
                for y in 0..h as usize {
                    let src = p.offset(y as isize * pitch as isize);
                    std::ptr::copy_nonoverlapping(src, out.as_mut_ptr().add(y * row), row);
                }
                b2.Unlock2D()?;
            } else {
                let mut p: *mut u8 = std::ptr::null_mut();
                let mut len = 0u32;
                buf.Lock(&mut p, None, Some(&mut len))?;
                let n = out.len().min(len as usize);
                std::ptr::copy_nonoverlapping(p, out.as_mut_ptr(), n);
                buf.Unlock()?;
            }
            for px in out.chunks_exact_mut(4) {
                px[3] = 255;
            }
            Ok(Some(Frame { t, bgra: out, w, h }))
        }
    }
}

/// Une piste son AAC lue dans le MP4 : config du décodeur, échantillons (position, taille), décalage initial.
struct AacTrack {
    asc: Vec<u8>,
    rate: u32,
    channels: u32,
    samples: Vec<(u64, u32)>,
    skip: u64,
}

/// Longueur d'un descripteur MPEG-4 (1 à 4 octets).
fn descr_len(b: &[u8], i: &mut usize) -> usize {
    let mut n = 0usize;
    for _ in 0..4 {
        let Some(&c) = b.get(*i) else { break };
        *i += 1;
        n = (n << 7) | (c & 0x7f) as usize;
        if c & 0x80 == 0 {
            break;
        }
    }
    n
}

/// AudioSpecificConfig dans « esds ».
fn esds_asc(e: &[u8]) -> Option<Vec<u8>> {
    let mut i = 4; // version + drapeaux
    while i < e.len() {
        let tag = e[i];
        i += 1;
        let len = descr_len(e, &mut i);
        match tag {
            0x03 => {
                let flags = *e.get(i + 2)?;
                i += 3;
                if flags & 0x80 != 0 {
                    i += 2;
                }
                if flags & 0x40 != 0 {
                    i += 1 + *e.get(i)? as usize;
                }
                if flags & 0x20 != 0 {
                    i += 2;
                }
            }
            0x04 => i += 13,
            0x05 => return e.get(i..i + len).map(|x| x.to_vec()),
            _ => i += len,
        }
    }
    None
}

fn aac_track(p: &Path, index: usize) -> std::result::Result<AacTrack, String> {
    let moov = read_moov(p).map_err(|e| e.to_string())?;
    let trak = boxes(&moov)
        .into_iter()
        .filter(|(k, t)| k == b"trak" && child(t, b"mdia").and_then(|m| child(m, b"hdlr")).and_then(|h| h.get(8..12)) == Some(b"soun"))
        .nth(index)
        .map(|(_, t)| t)
        .ok_or("piste son introuvable")?;
    let mdia = child(trak, b"mdia").ok_or("mdia")?;
    let stbl = child(mdia, b"minf").and_then(|m| child(m, b"stbl")).ok_or("stbl")?;
    let stsd = child(stbl, b"stsd").ok_or("stsd")?;
    // stsd : version(4) + nombre(4) puis l'entrée « mp4a » (en-tête 8 + 28 octets) et ses boîtes
    let entry = boxes(&stsd[8..]).into_iter().next().ok_or("stsd vide")?;
    if &entry.0 != b"mp4a" {
        return Err("son non AAC".into());
    }
    let channels = be32(entry.1, 16) >> 16;
    let rate = be32(entry.1, 24) >> 16;
    let esds = child(entry.1.get(28..).unwrap_or(&[]), b"esds").ok_or("esds")?;
    let asc = esds_asc(esds).ok_or("config AAC absente")?;
    // tailles
    let stsz = child(stbl, b"stsz").ok_or("stsz")?;
    let (fixed, count) = (be32(stsz, 4), be32(stsz, 8) as usize);
    let sizes: Vec<u32> = (0..count).map(|i| if fixed != 0 { fixed } else { be32(stsz, 12 + i * 4) }).collect();
    // positions des blocs
    let chunks: Vec<u64> = if let Some(c) = child(stbl, b"co64") {
        (0..be32(c, 4) as usize).map(|i| be64(c, 8 + i * 8)).collect()
    } else {
        let c = child(stbl, b"stco").ok_or("stco")?;
        (0..be32(c, 4) as usize).map(|i| be32(c, 8 + i * 4) as u64).collect()
    };
    let stsc = child(stbl, b"stsc").ok_or("stsc")?;
    let runs: Vec<(usize, usize)> = (0..be32(stsc, 4) as usize).map(|i| (be32(stsc, 8 + i * 12) as usize, be32(stsc, 12 + i * 12) as usize)).collect();
    let mut samples = Vec::with_capacity(count);
    let mut k = 0usize;
    for (ci, &off) in chunks.iter().enumerate() {
        let per = runs.iter().rev().find(|r| r.0 <= ci + 1).map(|r| r.1).unwrap_or(1);
        let mut o = off;
        for _ in 0..per {
            if k >= count {
                break;
            }
            samples.push((o, sizes[k]));
            o += sizes[k] as u64;
            k += 1;
        }
    }
    // liste de montage : début décalé (silence d'amorce de l'encodeur AAC)
    let skip = child(trak, b"edts")
        .and_then(|e| child(e, b"elst"))
        .map(|l| if l[0] == 1 { be64(l, 16) } else { be32(l, 12) as u64 })
        .filter(|&v| v != u32::MAX as u64 && v != u64::MAX && v < rate as u64)
        .unwrap_or(0);
    Ok(AacTrack { asc, rate, channels, samples, skip })
}

/// Décodeur AAC de Windows → PCM 16 bits.
fn aac_decoder(t: &AacTrack) -> Result<IMFTransform> {
    unsafe {
        let list = super::venc::enum_mfts(MFT_CATEGORY_AUDIO_DECODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, MFMediaType_Audio, MFAudioFormat_AAC, MFAudioFormat_PCM);
        let a = list.first().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let mft: IMFTransform = a.ActivateObject()?;
        let it = MFCreateMediaType()?;
        it.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        it.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        it.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, t.rate)?;
        it.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, t.channels)?;
        it.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        let mut ud = vec![0u8; 12];
        ud[2] = 0xfe; // wAudioProfileLevelIndication
        ud.extend_from_slice(&t.asc);
        it.SetBlob(&MF_MT_USER_DATA, &ud)?;
        mft.SetInputType(0, &it, 0)?;
        let ot = MFCreateMediaType()?;
        ot.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        ot.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        ot.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        ot.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, t.rate)?;
        ot.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, t.channels)?;
        ot.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2 * t.channels)?;
        ot.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 2 * t.channels * t.rate)?;
        mft.SetOutputType(0, &ot, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(mft)
    }
}

/// Son d'une piste entre t0 et t1 (None = jusqu'au bout), PCM 48 kHz stéréo.
/// Lu directement dans le MP4 (l'ordre des pistes est garanti), décodé par Windows.
pub fn audio_track(p: &Path, index: usize, t0: f64, t1: Option<f64>) -> Result<Vec<i16>> {
    let err = |e: String| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e);
    let tr = aac_track(p, index).map_err(err)?;
    if tr.rate != 48_000 || tr.channels != 2 {
        return Err(err(format!("son en {} Hz / {} canaux non pris en charge", tr.rate, tr.channels)));
    }
    let want = t1.map(|e| (((e - t0).max(0.0)) * 48_000.0) as usize * 2);
    // trame AAC de départ (une de plus avant pour amorcer le décodeur)
    let first_sample = (t0.max(0.0) * 48_000.0) as u64 + tr.skip;
    let k0 = (first_sample / 1024).saturating_sub(1) as usize;
    let mut drop_n = ((first_sample - k0 as u64 * 1024) * 2) as usize;
    let mut f = std::fs::File::open(p).map_err(|e| err(e.to_string()))?;
    let mft = aac_decoder(&tr)?;
    let mut out: Vec<i16> = Vec::with_capacity(want.unwrap_or(tr.samples.len() * 2048));
    let mut raw: Vec<(i64, Vec<u8>)> = Vec::new();
    let mut take = |raw: &mut Vec<(i64, Vec<u8>)>, out: &mut Vec<i16>| {
        for (_, b) in raw.drain(..) {
            let mut pcm: Vec<i16> = b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
            if drop_n > 0 {
                let d = drop_n.min(pcm.len());
                pcm.drain(..d);
                drop_n -= d;
            }
            out.extend_from_slice(&pcm);
        }
    };
    for (k, &(off, size)) in tr.samples.iter().enumerate().skip(k0) {
        if let Some(w) = want {
            if out.len() >= w {
                break;
            }
        }
        let mut b = vec![0u8; size as usize];
        f.seek(SeekFrom::Start(off)).and_then(|_| f.read_exact(&mut b)).map_err(|e| err(e.to_string()))?;
        unsafe {
            let s = super::venc::mem_sample(size)?;
            let mb = s.GetBufferByIndex(0)?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            mb.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(b.as_ptr(), ptr, b.len());
            mb.Unlock()?;
            mb.SetCurrentLength(size)?;
            s.SetSampleTime(k as i64 * 1024 * 10_000_000 / 48_000)?;
            s.SetSampleDuration(1024 * 10_000_000 / 48_000)?;
            if let Err(e) = mft.ProcessInput(0, &s, 0) {
                if e.code() != MF_E_NOTACCEPTING {
                    return Err(e);
                }
                while super::venc::take_output(&mft, 1024 * 4 * 2, &mut raw)? {}
                take(&mut raw, &mut out);
                mft.ProcessInput(0, &s, 0)?;
            }
            while super::venc::take_output(&mft, 1024 * 4 * 2, &mut raw)? {}
        }
        take(&mut raw, &mut out);
    }
    unsafe {
        let _ = mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        while super::venc::take_output(&mft, 1024 * 4 * 2, &mut raw)? {}
    }
    take(&mut raw, &mut out);
    if let Some(w) = want {
        out.resize(w, 0);
    }
    Ok(out)
}

pub fn write_wav(path: &Path, pcm: &[i16]) -> std::io::Result<()> {
    std::fs::write(path, wav_bytes(pcm))
}

/// Fichier WAV complet (48 kHz stéréo 16 bits) en mémoire.
pub fn wav_bytes(pcm: &[i16]) -> Vec<u8> {
    let data = pcm.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&48_000u32.to_le_bytes());
    b.extend_from_slice(&192_000u32.to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for v in pcm {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

/// Images (JPEG, largeur `width`) aux instants demandés.
pub fn snapshots(p: &Path, times: &[f64], width: u32, out: &dyn Fn(usize) -> std::path::PathBuf) -> Result<Vec<std::path::PathBuf>> {
    let r = Reader::open(p, true)?;
    let Some(st) = r.video else { return Ok(Vec::new()) };
    r.only(st)?;
    r.want_rgb(st)?;
    let size = r.frame_size(st)?;
    let mut done = Vec::new();
    for (i, &t) in times.iter().enumerate() {
        r.seek(t)?;
        if let Some(f) = r.next_frame(st, size)? {
            let o = out(i);
            if super::image::save(&o, &f.bgra, f.w, f.h, Some(width)).is_ok() {
                done.push(o);
            }
        }
    }
    Ok(done)
}
