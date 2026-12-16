//! Son de confirmation (sauvegarde d'un clip, capture d'écran) : le bip de FlashRec ou un son choisi par l'utilisateur.
//! Le son choisi est décodé et raccourci par l'interface, puis gardé ici en WAV 48 kHz stéréo.

use std::path::PathBuf;

use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

use crate::config::{Config, appdata_dir};

/// Taille maximale du fichier choisi (1 Mo).
pub const MAX_BYTES: u64 = 1024 * 1024;
/// Durée maximale gardée, en secondes.
const MAX_SECS: usize = 3;
const EXT: &[&str] = &["mp3", "wav", "ogg", "m4a", "aac", "flac", "opus", "webm"];

fn file() -> PathBuf {
    appdata_dir().join("son.wav")
}

/// Le bip d'origine : deux notes courtes qui montent.
fn bip() -> Vec<i16> {
    let mut v = Vec::new();
    for (hz, ms) in [(880.0f64, 60usize), (1320.0, 80)] {
        let n = 48 * ms;
        for i in 0..n {
            let edge = (i.min(n - i) as f64 / 240.0).min(1.0); // 5 ms de fondu : pas de clic
            let s = ((i as f64 / 48_000.0 * hz * std::f64::consts::TAU).sin() * edge * 16_000.0) as i16;
            v.extend([s, s]);
        }
    }
    v
}

fn custom() -> Option<Vec<i16>> {
    let b = std::fs::read(file()).ok()?;
    Some(b.get(44..)?.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect())
}

/// Joue le son choisi au volume réglé, sans bloquer.
pub fn play(cfg: &Config) {
    let vol = (cfg.get_u64("save_sound_volume").min(100) as f32) / 100.0;
    let own = !cfg.get_str("save_sound").is_empty();
    if vol <= 0.0 {
        return;
    }
    std::thread::spawn(move || {
        let pcm = if own { custom().unwrap_or_else(bip) } else { bip() };
        let pcm: Vec<i16> = pcm.iter().map(|s| (*s as f32 * vol) as i16).collect();
        let wav = crate::native::reader::wav_bytes(&pcm);
        // appel bloquant : `wav` reste en mémoire jusqu'à la fin du son
        unsafe {
            if !PlaySoundW(PCWSTR(wav.as_ptr() as *const u16), None, SND_MEMORY | SND_NODEFAULT).as_bool() {
                crate::recorder::log_event("son de confirmation : lecture refusée par Windows");
            }
        }
    });
}

/// Contenu du fichier choisi, s'il est d'un format audio et ne dépasse pas 1 Mo.
pub fn read(path: &str) -> Result<Vec<u8>, String> {
    let p = std::path::Path::new(path);
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !EXT.contains(&ext.as_str()) {
        return Err("Choisis un fichier audio (MP3, WAV, OGG, M4A, FLAC).".into());
    }
    if p.metadata().map_err(|e| e.to_string())?.len() > MAX_BYTES {
        return Err("Ce son est trop lourd : 1 Mo maximum.".into());
    }
    std::fs::read(p).map_err(|e| e.to_string())
}

/// Garde le son décodé (48 kHz stéréo).
pub fn save(mut pcm: Vec<i16>) -> Result<(), String> {
    pcm.truncate(MAX_SECS * 48_000 * 2);
    if pcm.len() < 200 {
        return Err("Ce son est vide ou illisible.".into());
    }
    crate::native::reader::write_wav(&file(), &pcm).map_err(|e| e.to_string())
}
