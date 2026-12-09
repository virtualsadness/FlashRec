//! Son : PCM 48 kHz stéréo → AAC (encodeur AAC fourni avec Windows).

use windows::Win32::Media::MediaFoundation::*;
use windows::core::Result;

use super::venc::{enum_mfts, mem_sample, take_output};

pub const RATE: u32 = 48_000;
/// AudioSpecificConfig : AAC-LC, 48 kHz, stéréo.
pub const ASC: [u8; 2] = [0x11, 0x90];

/// Renvoie les trames AAC (1024 échantillons chacune).
pub fn encode(pcm: &[i16]) -> Result<Vec<Vec<u8>>> {
    encode_at(pcm, 192)
}

/// Débits possibles de l'encodeur de Windows : 96, 128, 160 ou 192 kb/s.
pub fn kbps(want: u32) -> u32 {
    match want {
        0..=96 => 96,
        97..=128 => 128,
        129..=160 => 160,
        _ => 192,
    }
}

pub fn encode_at(pcm: &[i16], kb: u32) -> Result<Vec<Vec<u8>>> {
    unsafe {
        let list = enum_mfts(MFT_CATEGORY_AUDIO_ENCODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, MFMediaType_Audio, MFAudioFormat_PCM, MFAudioFormat_AAC);
        let a = list.first().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let mft: IMFTransform = a.ActivateObject()?;
        let ot = MFCreateMediaType()?;
        ot.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        ot.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        ot.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        ot.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        ot.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        ot.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, kbps(kb) * 125)?;
        ot.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        mft.SetOutputType(0, &ot, 0)?;
        let it = MFCreateMediaType()?;
        it.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        it.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        it.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        it.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        it.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        it.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        it.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4)?;
        mft.SetInputType(0, &it, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

        let mut raw: Vec<(i64, Vec<u8>)> = Vec::new();
        let chunk = RATE as usize * 2 / 4; // 0,25 s
        let mut pos = 0usize;
        for part in pcm.chunks(chunk) {
            let bytes: Vec<u8> = part.iter().flat_map(|v| v.to_le_bytes()).collect();
            let s = mem_sample(bytes.len() as u32)?;
            let b = s.GetBufferByIndex(0)?;
            let mut p: *mut u8 = std::ptr::null_mut();
            b.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            b.Unlock()?;
            b.SetCurrentLength(bytes.len() as u32)?;
            let frames = (part.len() / 2) as i64;
            s.SetSampleTime(pos as i64 * 10_000_000 / RATE as i64)?;
            s.SetSampleDuration(frames * 10_000_000 / RATE as i64)?;
            pos += part.len() / 2;
            if let Err(e) = mft.ProcessInput(0, &s, 0) {
                if e.code() != MF_E_NOTACCEPTING {
                    return Err(e);
                }
                while take_output(&mft, 8192, &mut raw)? {}
                mft.ProcessInput(0, &s, 0)?;
            }
            while take_output(&mft, 8192, &mut raw)? {}
        }
        let _ = mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        while take_output(&mft, 8192, &mut raw)? {}
        Ok(raw.into_iter().map(|r| r.1).collect())
    }
}
